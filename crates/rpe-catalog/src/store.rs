//! SQLite-backed persistence for the catalog. Originals are never modified; this
//! store holds pointers to them plus cached metadata, non-destructive develop
//! settings, and cull state.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use chrono::SecondsFormat;
use rpe_core::{DevelopSettings, ImageMetadata};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};

use crate::backup::{self, BackupInfo, BackupReason};
use crate::error::{CatalogError, Result};
use crate::integrity::{self, IntegrityReport};
use crate::model::{
    Asset, AssetId, ColorLabel, CullState, DevelopAction, DevelopBatchControl,
    DevelopBatchProgress, DevelopBatchReport, DevelopBatchScope, DevelopHistoryEntry,
    DevelopHistoryId, DevelopSnapshot, DevelopSnapshotId, DevelopVersion, DevelopVersionId, Flag,
    ImportId, SnapshotSource, VersionSummary,
};

/// A side-effect-free peek at a catalog file's schema version and asset
/// count. Unlike [`Catalog::open`], this never migrates, backs up, or
/// creates the file, so it's safe to call on a catalog that's corrupt or
/// from a newer build (e.g. for `rpe catalog info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogPeek {
    pub schema_version: i32,
    /// `None` if the file doesn't have an `assets` table yet (empty catalog)
    /// or couldn't be read.
    pub asset_count: Option<i64>,
}

/// Outcome of [`Catalog::remove_asset`]: the file the removed asset pointed
/// at, and how many *other* catalogued assets still reference that same file.
/// Roll frames share one physical file, so `other_refs > 0` means the file is
/// still in use and must not be deleted from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub path: PathBuf,
    pub other_refs: usize,
}

pub fn peek(catalog_path: impl AsRef<Path>) -> Result<CatalogPeek> {
    let conn = Connection::open_with_flags(
        catalog_path.as_ref(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let schema_version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // `assets` may not exist yet (fresh/empty catalog) or the table may be
    // unreadable if the file is corrupt; either way, report `None` rather
    // than failing the whole peek over a count.
    let asset_count = conn
        .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
        .ok();
    Ok(CatalogPeek {
        schema_version,
        asset_count,
    })
}

/// The data needed to catalogue a newly discovered file.
#[derive(Debug, Clone)]
pub struct NewAsset {
    pub path: PathBuf,
    pub filename: String,
    pub content_hash: String,
    pub file_size: u64,
    pub captured_at: Option<String>,
    pub metadata: ImageMetadata,
    pub develop: DevelopSettings,
    /// 0-based frame within the file. 0 for ordinary RAWs; roll files (burst
    /// CR3s) unpack into one asset per frame, all sharing path + content_hash.
    pub frame_index: u32,
    /// The import run that's cataloguing this asset, if any.
    pub import_id: Option<ImportId>,
    /// For a frame extracted from a burst into its own standalone file: the
    /// source container's `"{content_hash}:{frame}"`, so a re-import of the same
    /// container is recognised as a duplicate even though the extracted file has
    /// its own bytes (and hash). `None` for ordinary, non-extracted assets.
    pub roll_origin: Option<String>,
}

/// One import run, recorded so its assets can be found as a group later. Only
/// imports that end up owning at least one asset are ever listed (see
/// [`Catalog::list_imports`]) — a run that imports nothing (all duplicates,
/// all failed, cancelled) simply never appears, so there's nothing to clean up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportInfo {
    pub id: ImportId,
    /// RFC3339 local timestamp, like `assets.imported_at`. Display-only —
    /// never used for ordering (same-second imports are common in tests and
    /// fast successive runs); order by `id` instead.
    pub started_at: String,
    /// The directory this run imported from, if known.
    pub source: Option<String>,
    pub asset_count: u64,
}

/// Current catalog schema version, stored in SQLite's `PRAGMA user_version`.
/// v0 = the original unversioned schema (one asset per file, `path` UNIQUE);
/// v1 = roll-file support (`frame_index` column, `UNIQUE(path, frame_index)`);
/// v2 = import tracking (`imports` table, `assets.import_id`);
/// v3 = burst-frame extraction provenance (`assets.roll_origin`).
/// v4 = per-version current Develop state and durable Develop History.
/// v5 = named Develop snapshots.
/// v6 = per-asset active (selected) Develop version, defaulting to Primary.
/// v7 = `assets.hidden` (issue #231's non-destructive folder removal).
pub const SCHEMA_VERSION: i32 = 7;

/// A catalog database.
pub struct Catalog {
    conn: Connection,
    /// On-disk location, if any. `None` for [`Catalog::open_in_memory`]
    /// catalogs, which skip backups (there's nothing to back up).
    path: Option<PathBuf>,
}

/// What happened while opening a catalog: whether it was migrated, and
/// whether a backup was taken along the way. Surfaced to callers (e.g. the
/// GUI shows "catalog upgraded from vN; backup saved to …") so open-time
/// side effects aren't silent.
#[derive(Debug, Clone, Default)]
pub struct OpenReport {
    /// `Some(v)` if the catalog was migrated from schema version `v`.
    pub migrated_from: Option<i32>,
    /// The mandatory pre-migration backup, if a migration ran.
    pub premigration_backup: Option<BackupInfo>,
    /// A scheduled backup taken because the last one was stale, if any.
    pub scheduled_backup: Option<BackupInfo>,
}

impl Catalog {
    /// Open (creating if needed) a catalog at `path`. Delegates to
    /// [`Catalog::open_with_report`] and discards the report; use that
    /// directly to learn whether a migration/backup happened.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let (cat, _report) = Self::open_with_report(path)?;
        Ok(cat)
    }

    /// Open (creating if needed) a catalog at `path`, returning an
    /// [`OpenReport`] describing any migration/backup that happened.
    pub fn open_with_report(path: impl AsRef<Path>) -> Result<(Self, OpenReport)> {
        let path = path.as_ref().to_path_buf();
        let conn = Connection::open(&path)?;
        let cat = Catalog {
            conn,
            path: Some(path),
        };
        let report = cat.init_schema()?;
        Ok((cat, report))
    }

    /// In-memory catalog (used by tests). No path, so no backups are ever
    /// taken for it.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let cat = Catalog { conn, path: None };
        cat.init_schema()?;
        Ok(cat)
    }

    /// Take a backup of this catalog into its sibling `backups/` directory.
    /// Fails with [`CatalogError::NoBackupPath`] for in-memory catalogs.
    pub fn backup(&self, reason: BackupReason) -> Result<BackupInfo> {
        let path = self.path.as_ref().ok_or(CatalogError::NoBackupPath)?;
        backup::perform_backup(&self.conn, path, reason)
    }

    /// This catalog's on-disk path, if any (`None` for in-memory catalogs).
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Quick integrity check, cheap enough to run on every open: `PRAGMA
    /// quick_check` + `PRAGMA foreign_key_check`.
    pub fn check_quick(&self) -> Result<IntegrityReport> {
        integrity::check_quick(&self.conn)
    }

    /// Deep, on-demand integrity check: `PRAGMA integrity_check` plus
    /// app-level row validation (JSON blobs parse, label/rating are valid).
    /// Returns a structured report rather than pass/fail so a caller can
    /// point at exactly which assets are affected.
    pub fn check_deep(&self) -> Result<IntegrityReport> {
        integrity::check_deep(&self.conn)
    }

    /// If the newest `scheduled` backup is missing or older than a day, take
    /// one and prune stale backups. Best-effort: a failure here must not
    /// block opening the catalog (only the mandatory pre-migration backup
    /// can do that).
    fn maybe_scheduled_backup(&self) -> Option<BackupInfo> {
        let path = self.path.as_ref()?;
        let backups = backup::list_backups(path).ok()?;
        let newest_scheduled = backups.iter().find(|b| b.reason == BackupReason::Scheduled);
        let stale = newest_scheduled.is_none_or(|b| {
            chrono::Local::now().naive_local() - b.created_at > chrono::Duration::days(1)
        });
        let taken = if stale {
            backup::perform_backup(&self.conn, path, BackupReason::Scheduled).ok()
        } else {
            None
        };
        // Reuse the listing already fetched above instead of re-scanning the
        // backups directory.
        let _ = backup::prune_backup_list(backups);
        taken
    }

    /// Create or migrate the schema, versioned via `PRAGMA user_version`.
    /// Version 0 is both "empty database" and "legacy pre-versioning catalog"
    /// (they're distinguished by whether an `assets` table already exists).
    /// Catalogs newer than this build refuse to open rather than corrupt data.
    ///
    /// Any version below [`SCHEMA_VERSION`] runs every missing step in order
    /// (v0→v1, v1→v2, …) in one open, per `docs/CATALOG-COMPAT.md`. The
    /// mandatory pre-migration backup happens once, before the first step, for
    /// any on-disk catalog that already has an `assets` table.
    fn init_schema(&self) -> Result<OpenReport> {
        self.conn
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        let version: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let mut report = OpenReport::default();
        if version > SCHEMA_VERSION {
            return Err(CatalogError::SchemaTooNew(version, SCHEMA_VERSION));
        }
        if version < SCHEMA_VERSION {
            let has_assets: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='assets')",
                [],
                |r| r.get(0),
            )?;
            if has_assets {
                // Non-empty legacy catalog: back up before migrating. In-memory
                // catalogs (no path) skip this — nothing to back up to, and
                // tests use them throughout.
                if let Some(path) = &self.path {
                    let info =
                        backup::perform_backup(&self.conn, path, BackupReason::PreMigration)?;
                    report.premigration_backup = Some(info);
                }
                let mut from = version;
                if from == 0 {
                    self.migrate_v0_to_v1()?;
                    from = 1;
                }
                if from == 1 {
                    self.migrate_v1_to_v2()?;
                    from = 2;
                }
                if from == 2 {
                    self.migrate_v2_to_v3()?;
                    from = 3;
                }
                if from == 3 {
                    self.migrate_v3_to_v4()?;
                    from = 4;
                }
                if from == 4 {
                    self.migrate_v4_to_v5()?;
                    from = 5;
                }
                if from == 5 {
                    self.migrate_v5_to_v6()?;
                    from = 6;
                }
                if from == 6 {
                    self.migrate_v6_to_v7()?;
                }
                report.migrated_from = Some(version);
            } else {
                self.create_schema()?;
            }
            self.conn
                .execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
        }

        let quick = self.check_quick()?;
        if !quick.is_clean() {
            return Err(CatalogError::IntegrityFailed(quick));
        }

        report.scheduled_backup = self.maybe_scheduled_backup();
        Ok(report)
    }

    /// The current schema, created fresh.
    fn create_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS imports (
                id         INTEGER PRIMARY KEY,
                started_at TEXT NOT NULL,
                source     TEXT
            );

            CREATE TABLE IF NOT EXISTS assets (
                id            INTEGER PRIMARY KEY,
                path          TEXT NOT NULL,
                frame_index   INTEGER NOT NULL DEFAULT 0,
                filename      TEXT NOT NULL,
                content_hash  TEXT NOT NULL,
                file_size     INTEGER NOT NULL,
                imported_at   TEXT NOT NULL,
                captured_at   TEXT,
                metadata_json TEXT NOT NULL,
                rating        INTEGER NOT NULL DEFAULT 0,
                flag          INTEGER NOT NULL DEFAULT 0,
                label         TEXT NOT NULL DEFAULT 'none',
                notes         TEXT,
                missing       INTEGER NOT NULL DEFAULT 0,
                import_id     INTEGER REFERENCES imports(id),
                roll_origin   TEXT,
                hidden        INTEGER NOT NULL DEFAULT 0,
                UNIQUE (path, frame_index)
            );

            CREATE INDEX IF NOT EXISTS idx_assets_hash     ON assets(content_hash);
            CREATE INDEX IF NOT EXISTS idx_assets_captured ON assets(captured_at);
            CREATE INDEX IF NOT EXISTS idx_assets_rating   ON assets(rating);
            CREATE INDEX IF NOT EXISTS idx_assets_import   ON assets(import_id);
            CREATE INDEX IF NOT EXISTS idx_assets_roll_origin ON assets(roll_origin);

            CREATE TABLE IF NOT EXISTS develop_versions (
                id                   INTEGER PRIMARY KEY,
                asset_id             INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
                ordinal              INTEGER NOT NULL CHECK (ordinal > 0),
                name                 TEXT NOT NULL,
                name_key             TEXT NOT NULL,
                is_primary           INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
                current_develop_json TEXT NOT NULL,
                created_at           TEXT NOT NULL,
                UNIQUE (asset_id, id),
                UNIQUE (asset_id, ordinal),
                UNIQUE (asset_id, name_key)
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_develop_versions_one_primary
                ON develop_versions(asset_id) WHERE is_primary = 1;

            CREATE TABLE IF NOT EXISTS develop_version_sequences (
                asset_id     INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
                next_ordinal INTEGER NOT NULL CHECK (next_ordinal > 0)
            );

            CREATE TABLE IF NOT EXISTS develop_history (
                id                INTEGER PRIMARY KEY,
                version_id        INTEGER NOT NULL REFERENCES develop_versions(id) ON DELETE CASCADE,
                created_at        TEXT NOT NULL,
                action_key        TEXT NOT NULL,
                label             TEXT NOT NULL,
                develop_json      TEXT NOT NULL,
                source_history_id INTEGER REFERENCES develop_history(id) ON DELETE SET NULL
            );
            CREATE INDEX IF NOT EXISTS idx_develop_history_version_id_desc
                ON develop_history(version_id, id DESC);

            CREATE TABLE IF NOT EXISTS develop_snapshots (
                id                INTEGER PRIMARY KEY,
                version_id        INTEGER NOT NULL REFERENCES develop_versions(id) ON DELETE CASCADE,
                name              TEXT NOT NULL,
                name_key          TEXT NOT NULL,
                created_at        TEXT NOT NULL,
                develop_json      TEXT NOT NULL,
                source_history_id INTEGER REFERENCES develop_history(id) ON DELETE SET NULL,
                UNIQUE (version_id, name_key)
            );
            CREATE INDEX IF NOT EXISTS idx_develop_snapshots_version_id_desc
                ON develop_snapshots(version_id, id DESC);

            CREATE TABLE IF NOT EXISTS asset_active_versions (
                asset_id   INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
                version_id INTEGER NOT NULL UNIQUE,
                FOREIGN KEY (asset_id, version_id) REFERENCES develop_versions(asset_id, id)
            );

            CREATE TABLE IF NOT EXISTS tags (
                id   INTEGER PRIMARY KEY,
                name TEXT NOT NULL UNIQUE
            );

            CREATE TABLE IF NOT EXISTS asset_tags (
                asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
                tag_id   INTEGER NOT NULL REFERENCES tags(id)   ON DELETE CASCADE,
                PRIMARY KEY (asset_id, tag_id)
            );
            "#,
        )?;
        Ok(())
    }

    /// v0 → v1: add `frame_index` and relax `path UNIQUE` to
    /// `UNIQUE(path, frame_index)`. SQLite can't alter constraints in place, so
    /// the assets table is rebuilt and rows copied (ids preserved — `asset_tags`
    /// references stay valid). Every pre-roll asset is frame 0 of its file.
    fn migrate_v0_to_v1(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA foreign_keys = OFF;
            BEGIN;

            CREATE TABLE assets_v1 (
                id            INTEGER PRIMARY KEY,
                path          TEXT NOT NULL,
                frame_index   INTEGER NOT NULL DEFAULT 0,
                filename      TEXT NOT NULL,
                content_hash  TEXT NOT NULL,
                file_size     INTEGER NOT NULL,
                imported_at   TEXT NOT NULL,
                captured_at   TEXT,
                metadata_json TEXT NOT NULL,
                develop_json  TEXT NOT NULL,
                rating        INTEGER NOT NULL DEFAULT 0,
                flag          INTEGER NOT NULL DEFAULT 0,
                label         TEXT NOT NULL DEFAULT 'none',
                notes         TEXT,
                missing       INTEGER NOT NULL DEFAULT 0,
                UNIQUE (path, frame_index)
            );

            INSERT INTO assets_v1
                (id, path, frame_index, filename, content_hash, file_size,
                 imported_at, captured_at, metadata_json, develop_json,
                 rating, flag, label, notes, missing)
            SELECT
                 id, path, 0, filename, content_hash, file_size,
                 imported_at, captured_at, metadata_json, develop_json,
                 rating, flag, label, notes, missing
            FROM assets;

            DROP TABLE assets;
            ALTER TABLE assets_v1 RENAME TO assets;

            CREATE INDEX IF NOT EXISTS idx_assets_hash     ON assets(content_hash);
            CREATE INDEX IF NOT EXISTS idx_assets_captured ON assets(captured_at);
            CREATE INDEX IF NOT EXISTS idx_assets_rating   ON assets(rating);

            COMMIT;
            PRAGMA foreign_keys = ON;
            "#,
        )?;
        Ok(())
    }

    /// v1 → v2: add the `imports` table and a nullable `assets.import_id` FK.
    /// Purely additive (new table, new column with a NULL default), so unlike
    /// `migrate_v0_to_v1` this needs no table rebuild — every existing asset's
    /// `import_id` becomes NULL, i.e. "(untracked)".
    fn migrate_v1_to_v2(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            BEGIN;

            CREATE TABLE imports (
                id         INTEGER PRIMARY KEY,
                started_at TEXT NOT NULL,
                source     TEXT
            );

            ALTER TABLE assets ADD COLUMN import_id INTEGER REFERENCES imports(id);

            CREATE INDEX idx_assets_import ON assets(import_id);

            COMMIT;
            "#,
        )?;
        Ok(())
    }

    /// v2 → v3: add the nullable `assets.roll_origin` column that records, for a
    /// frame extracted from a burst into its own standalone file, the source
    /// container's `"{content_hash}:{frame}"`. Purely additive (new nullable
    /// column, no table rebuild); every existing asset's `roll_origin` becomes
    /// NULL ("not an extracted frame"), which is exactly right.
    fn migrate_v2_to_v3(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            BEGIN;
            ALTER TABLE assets ADD COLUMN roll_origin TEXT;
            CREATE INDEX idx_assets_roll_origin ON assets(roll_origin);
            COMMIT;
            "#,
        )?;
        Ok(())
    }

    /// v3 -> v4: move the canonical Develop state from `assets` into a
    /// Primary version and seed one truthful migration baseline per asset.
    fn migrate_v3_to_v4(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA foreign_keys = OFF;
            BEGIN;

            CREATE TEMP TABLE develop_state_v3 (
                asset_id    INTEGER PRIMARY KEY,
                develop_json TEXT NOT NULL
            );
            INSERT INTO develop_state_v3 (asset_id, develop_json)
                SELECT id, develop_json FROM assets;

            CREATE TABLE assets_v4 (
                id            INTEGER PRIMARY KEY,
                path          TEXT NOT NULL,
                frame_index   INTEGER NOT NULL DEFAULT 0,
                filename      TEXT NOT NULL,
                content_hash  TEXT NOT NULL,
                file_size     INTEGER NOT NULL,
                imported_at   TEXT NOT NULL,
                captured_at   TEXT,
                metadata_json TEXT NOT NULL,
                rating        INTEGER NOT NULL DEFAULT 0,
                flag          INTEGER NOT NULL DEFAULT 0,
                label         TEXT NOT NULL DEFAULT 'none',
                notes         TEXT,
                missing       INTEGER NOT NULL DEFAULT 0,
                import_id     INTEGER REFERENCES imports(id),
                roll_origin   TEXT,
                UNIQUE (path, frame_index)
            );
            INSERT INTO assets_v4
                (id, path, frame_index, filename, content_hash, file_size,
                 imported_at, captured_at, metadata_json, rating, flag, label,
                 notes, missing, import_id, roll_origin)
            SELECT
                 id, path, frame_index, filename, content_hash, file_size,
                 imported_at, captured_at, metadata_json, rating, flag, label,
                 notes, missing, import_id, roll_origin
            FROM assets;

            DROP TABLE assets;
            ALTER TABLE assets_v4 RENAME TO assets;
            CREATE INDEX idx_assets_hash        ON assets(content_hash);
            CREATE INDEX idx_assets_captured    ON assets(captured_at);
            CREATE INDEX idx_assets_rating      ON assets(rating);
            CREATE INDEX idx_assets_import      ON assets(import_id);
            CREATE INDEX idx_assets_roll_origin ON assets(roll_origin);

            CREATE TABLE develop_versions (
                id                   INTEGER PRIMARY KEY,
                asset_id             INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
                ordinal              INTEGER NOT NULL CHECK (ordinal > 0),
                name                 TEXT NOT NULL,
                name_key             TEXT NOT NULL,
                is_primary           INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
                current_develop_json TEXT NOT NULL,
                created_at           TEXT NOT NULL,
                UNIQUE (asset_id, id),
                UNIQUE (asset_id, ordinal),
                UNIQUE (asset_id, name_key)
            );
            CREATE UNIQUE INDEX idx_develop_versions_one_primary
                ON develop_versions(asset_id) WHERE is_primary = 1;

            CREATE TABLE develop_version_sequences (
                asset_id     INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
                next_ordinal INTEGER NOT NULL CHECK (next_ordinal > 0)
            );

            CREATE TABLE develop_history (
                id                INTEGER PRIMARY KEY,
                version_id        INTEGER NOT NULL REFERENCES develop_versions(id) ON DELETE CASCADE,
                created_at        TEXT NOT NULL,
                action_key        TEXT NOT NULL,
                label             TEXT NOT NULL,
                develop_json      TEXT NOT NULL,
                source_history_id INTEGER REFERENCES develop_history(id) ON DELETE SET NULL
            );
            CREATE INDEX idx_develop_history_version_id_desc
                ON develop_history(version_id, id DESC);

            INSERT INTO develop_versions
                (asset_id, ordinal, name, name_key, is_primary,
                 current_develop_json, created_at)
            SELECT asset_id, 1, 'Primary', 'primary', 1, develop_json,
                   strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
            FROM develop_state_v3 ORDER BY asset_id;

            INSERT INTO develop_version_sequences (asset_id, next_ordinal)
                SELECT id, 2 FROM assets ORDER BY id;

            INSERT INTO develop_history
                (version_id, created_at, action_key, label, develop_json)
            SELECT dv.id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                   'history_enabled', 'State before History was enabled',
                   state.develop_json
            FROM develop_versions dv
            JOIN develop_state_v3 state ON state.asset_id = dv.asset_id
            ORDER BY dv.id;

            DROP TABLE develop_state_v3;
            COMMIT;
            PRAGMA foreign_keys = ON;
            "#,
        )?;
        Ok(())
    }

    /// v4 -> v5: add immutable named Develop snapshots. Existing catalogs
    /// intentionally receive none; snapshots are user-created milestones.
    fn migrate_v4_to_v5(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            BEGIN;
            CREATE TABLE develop_snapshots (
                id                INTEGER PRIMARY KEY,
                version_id        INTEGER NOT NULL REFERENCES develop_versions(id) ON DELETE CASCADE,
                name              TEXT NOT NULL,
                name_key          TEXT NOT NULL,
                created_at        TEXT NOT NULL,
                develop_json      TEXT NOT NULL,
                source_history_id INTEGER REFERENCES develop_history(id) ON DELETE SET NULL,
                UNIQUE (version_id, name_key)
            );
            CREATE INDEX idx_develop_snapshots_version_id_desc
                ON develop_snapshots(version_id, id DESC);
            COMMIT;
            "#
        )?;
        Ok(())
    }

    /// v5 -> v6: add the per-asset active (selected) Develop version mapping
    /// (#276). Purely additive (new table only), so unlike `migrate_v0_to_v1`
    /// this needs no rebuild of `develop_versions` — the composite
    /// `UNIQUE (asset_id, id)` the FK relies on already exists as of v3->v4.
    /// Every existing asset selects its Primary version.
    fn migrate_v5_to_v6(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            BEGIN;
            CREATE TABLE asset_active_versions (
                asset_id   INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
                version_id INTEGER NOT NULL UNIQUE,
                FOREIGN KEY (asset_id, version_id) REFERENCES develop_versions(asset_id, id)
            );
            INSERT INTO asset_active_versions (asset_id, version_id)
                SELECT asset_id, id FROM develop_versions WHERE is_primary = 1;
            COMMIT;
            "#,
        )?;
        Ok(())
    }

    /// v6 -> v7: add `assets.hidden` (issue #231's non-destructive "Remove
    /// folder from catalog"). Purely additive — every existing asset defaults
    /// to visible (`hidden = 0`).
    fn migrate_v6_to_v7(&self) -> Result<()> {
        self.conn
            .execute_batch("ALTER TABLE assets ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;")?;
        Ok(())
    }

    /// Number of catalogued assets.
    pub fn count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// Insert a new asset, returning its id. Caller should check for duplicates
    /// first via [`Catalog::find_by_path`] / [`Catalog::find_by_hash`].
    pub fn insert_asset(&self, a: &NewAsset) -> Result<AssetId> {
        let metadata_json = serde_json::to_string(&a.metadata)?;
        let develop_json = a.develop.to_json()?;
        let imported_at = chrono::Local::now().to_rfc3339();
        let created_at = utc_timestamp();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            r#"INSERT INTO assets
               (path, frame_index, filename, content_hash, file_size, imported_at,
                captured_at, metadata_json, import_id, roll_origin)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"#,
            params![
                a.path.to_string_lossy(),
                a.frame_index,
                a.filename,
                a.content_hash,
                a.file_size as i64,
                imported_at,
                a.captured_at,
                metadata_json,
                a.import_id,
                a.roll_origin,
            ],
        )?;
        let asset_id = tx.last_insert_rowid();
        tx.execute(
            r#"INSERT INTO develop_versions
               (asset_id, ordinal, name, name_key, is_primary,
                current_develop_json, created_at)
               VALUES (?1, 1, 'Primary', 'primary', 1, ?2, ?3)"#,
            params![asset_id, develop_json, created_at],
        )?;
        let version_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO develop_version_sequences (asset_id, next_ordinal) VALUES (?1, 2)",
            params![asset_id],
        )?;
        tx.execute(
            r#"INSERT INTO develop_history
               (version_id, created_at, action_key, label, develop_json)
               VALUES (?1, ?2, 'import', 'Imported', ?3)"#,
            params![version_id, created_at, develop_json],
        )?;
        tx.execute(
            "INSERT INTO asset_active_versions (asset_id, version_id) VALUES (?1, ?2)",
            params![asset_id, version_id],
        )?;
        tx.commit()?;
        Ok(asset_id)
    }

    /// Record the start of an import run, returning its id. Called once up
    /// front (before any file is probed/inserted) so every asset the run
    /// catalogues — including ones inserted after a crash mid-run — can carry
    /// this id. The row is never deleted: a run that ends up importing
    /// nothing (all duplicates, all failed, cancelled) simply never appears in
    /// [`Catalog::list_imports`], which only surfaces imports owning ≥1 asset.
    pub fn begin_import(&self, source: Option<&Path>) -> Result<ImportId> {
        let started_at = chrono::Local::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO imports (started_at, source) VALUES (?1, ?2)",
            params![started_at, source.map(|p| p.to_string_lossy().to_string())],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Imports that own at least one asset, newest first. Ordered by `id`
    /// (never `started_at`): two imports can share a timestamp (fast
    /// successive runs, tests), and a tie there must not be able to reorder or
    /// merge two distinct events.
    pub fn list_imports(&self) -> Result<Vec<ImportInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id, i.started_at, i.source, COUNT(a.id)
             FROM imports i JOIN assets a ON a.import_id = i.id
             GROUP BY i.id
             ORDER BY i.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ImportInfo {
                id: r.get(0)?,
                started_at: r.get(1)?,
                source: r.get(2)?,
                asset_count: r.get::<_, i64>(3)? as u64,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Assets with no import event: legacy catalogs migrated from before
    /// import tracking, plus any asset inserted with no known source.
    pub fn count_untracked(&self) -> Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE import_id IS NULL",
            [],
            |r| r.get(0),
        )?;
        Ok(n as u64)
    }

    pub fn find_by_path(&self, path: impl AsRef<Path>) -> Result<Option<Asset>> {
        let path = path.as_ref().to_string_lossy().to_string();
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM {ASSET_FROM} WHERE path = ?1"),
                params![path],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    pub fn find_by_hash(&self, hash: &str) -> Result<Option<Asset>> {
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM {ASSET_FROM} WHERE content_hash = ?1"),
                params![hash],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    /// Frame-aware duplicate lookup: all frames of a roll share one file (and
    /// so one content hash); import dedup must key on `(hash, frame)` or only
    /// the first frame of a re-imported roll would be considered new.
    pub fn find_by_hash_and_frame(&self, hash: &str, frame_index: u32) -> Result<Option<Asset>> {
        let asset = self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLS} FROM {ASSET_FROM} WHERE content_hash = ?1 AND frame_index = ?2"
                ),
                params![hash, frame_index],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    /// Duplicate lookup for an **extracted** burst frame, keyed on its source
    /// container provenance (`"{container_hash}:{frame}"`). Frames extracted to
    /// their own standalone files each have distinct bytes/hash, so `(hash,
    /// frame)` can't recognise a re-imported container — this can.
    pub fn find_by_roll_origin(&self, roll_origin: &str) -> Result<Option<Asset>> {
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM {ASSET_FROM} WHERE roll_origin = ?1"),
                params![roll_origin],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    /// Snapshot of every catalogued content hash and the path it lives at
    /// (one representative row per hash — frames of a roll share both). A
    /// Copy-mode import consults this to avoid duplicating bytes that are
    /// already in the library.
    pub fn hash_index(&self) -> Result<std::collections::HashMap<String, PathBuf>> {
        let mut stmt = self
            .conn
            .prepare("SELECT content_hash, path FROM assets GROUP BY content_hash")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                PathBuf::from(r.get::<_, String>(1)?),
            ))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (hash, path) = row?;
            out.insert(hash, path);
        }
        Ok(out)
    }

    pub fn get(&self, id: AssetId) -> Result<Option<Asset>> {
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM {ASSET_FROM} WHERE assets.id = ?1"),
                params![id],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    /// All *visible* assets (excludes hidden — see [`Self::hide_assets`]),
    /// capture-time ascending (nulls last), then filename.
    pub fn all_assets(&self) -> Result<Vec<Asset>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM {ASSET_FROM} WHERE assets.hidden = 0 \
             ORDER BY captured_at IS NULL, captured_at, filename"
        ))?;
        let rows = stmt.query_map([], |r| self.row_to_asset(r))?;
        let mut out = Vec::new();
        for a in rows {
            out.push(a?);
        }
        for a in &mut out {
            a.cull.tags = self.tags_for(a.id)?;
        }
        Ok(out)
    }

    /// Every hidden asset (see [`Self::hide_assets`]), same ordering as
    /// [`Self::all_assets`] — feeds the Library sidebar's "Hidden" section so
    /// a folder can be restored.
    pub fn hidden_assets(&self) -> Result<Vec<Asset>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM {ASSET_FROM} WHERE assets.hidden = 1 \
             ORDER BY captured_at IS NULL, captured_at, filename"
        ))?;
        let rows = stmt.query_map([], |r| self.row_to_asset(r))?;
        let mut out = Vec::new();
        for a in rows {
            out.push(a?);
        }
        for a in &mut out {
            a.cull.tags = self.tags_for(a.id)?;
        }
        Ok(out)
    }

    /// Hide assets from the library without touching their rows, `develop`
    /// state, or original files (issue #231): [`Self::all_assets`] excludes
    /// them, but [`Self::get`], [`Self::find_by_path`], and the other
    /// by-content lookups used by import dedup still see them, so a matching
    /// re-import can [`Self::unhide_assets`] them instead of duplicating.
    /// Returns the number of rows actually flipped from visible to hidden.
    pub fn hide_assets(&self, ids: &[AssetId]) -> Result<usize> {
        self.set_hidden(ids, true)
    }

    /// Undo [`Self::hide_assets`] — the paired restore action.
    pub fn unhide_assets(&self, ids: &[AssetId]) -> Result<usize> {
        self.set_hidden(ids, false)
    }

    fn set_hidden(&self, ids: &[AssetId], hidden: bool) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = 0;
        {
            let mut stmt =
                tx.prepare("UPDATE assets SET hidden = ?1 WHERE id = ?2 AND hidden = ?3")?;
            for &id in ids {
                changed += stmt.execute(params![hidden as i64, id, !hidden as i64])?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Run a [`QuerySpec`](crate::query::QuerySpec) against the catalog, pushing
    /// the filter — and, when possible, the sort and page — into SQL so large
    /// catalogs need not be loaded fully into memory. Results match
    /// [`QuerySpec::apply`](crate::query::QuerySpec::apply) exactly.
    ///
    /// Fast path: when neither the `folder` nor `edited` predicate is set and the
    /// sort is one SQLite can order by a column (default / capture / import /
    /// rating), the whole query — `WHERE` + `ORDER BY` + `LIMIT`/`OFFSET` — runs
    /// in SQLite, so only the requested page is materialized. Otherwise the
    /// columnar `WHERE` still narrows the rows in SQL, and the exact semantics
    /// (the `folder`/`edited` predicates, the Unicode-lowercased filename sort,
    /// and the ISO/focal-length sorts that live in the metadata JSON) finish in
    /// memory via `QuerySpec::apply`.
    pub fn query(&self, spec: &crate::query::QuerySpec) -> Result<Vec<Asset>> {
        let (where_sql, params) = build_where(&spec.filter);

        let can_push_all = spec.filter.folder.is_none()
            && spec.filter.edited.is_none()
            && pushable_order(spec.sort).is_some();

        if can_push_all {
            let order = pushable_order(spec.sort).expect("pushable checked above");
            let mut sql = format!("SELECT {COLS} FROM {ASSET_FROM}");
            if !where_sql.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&where_sql);
            }
            sql.push_str(" ORDER BY ");
            sql.push_str(order);
            if let Some(p) = spec.page {
                sql.push_str(&format!(" LIMIT {} OFFSET {}", p.limit, p.offset));
            }
            let assets = self.select_assets(&sql, &params)?;
            return self.attach_tags_all(assets);
        }

        // General path: SQL narrows via the columnar WHERE; the exact result
        // (including folder/edited and the in-memory sorts) is produced by
        // `apply`. Tags are attached first because the in-memory `tag` predicate
        // reads them.
        let mut sql = format!("SELECT {COLS} FROM {ASSET_FROM}");
        if !where_sql.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&where_sql);
        }
        let candidates = self.select_assets(&sql, &params)?;
        let candidates = self.attach_tags_all(candidates)?;
        Ok(spec.apply(candidates))
    }

    /// Run an asset SELECT with positional params and map every row to an
    /// [`Asset`] (tags not attached — see [`Self::attach_tags_all`]).
    fn select_assets(&self, sql: &str, params: &[rusqlite::types::Value]) -> Result<Vec<Asset>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            self.row_to_asset(r)
        })?;
        let mut out = Vec::new();
        for a in rows {
            out.push(a?);
        }
        Ok(out)
    }

    fn attach_tags_all(&self, mut assets: Vec<Asset>) -> Result<Vec<Asset>> {
        for a in &mut assets {
            a.cull.tags = self.tags_for(a.id)?;
        }
        Ok(assets)
    }

    /// The Primary Develop version for an asset. Every asset has exactly one.
    pub fn primary_version(&self, asset_id: AssetId) -> Result<DevelopVersion> {
        self.conn
            .query_row(
                r#"SELECT id, asset_id, ordinal, name, is_primary, current_develop_json
                   FROM develop_versions
                   WHERE asset_id = ?1 AND is_primary = 1"#,
                params![asset_id],
                row_to_version,
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => CatalogError::AssetNotFound(asset_id),
                other => other.into(),
            })
    }

    /// Every Develop version for an asset, Primary first, then alternatives by
    /// immutable `ordinal` ascending. Names never affect order.
    pub fn develop_versions(&self, asset_id: AssetId) -> Result<Vec<DevelopVersion>> {
        self.ensure_asset(asset_id)?;
        let mut stmt = self.conn.prepare(
            r#"SELECT id, asset_id, ordinal, name, is_primary, current_develop_json
               FROM develop_versions
               WHERE asset_id = ?1
               ORDER BY is_primary DESC, ordinal ASC"#,
        )?;
        let rows = stmt.query_map(params![asset_id], row_to_version)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// The currently selected Develop version for an asset (Primary unless the
    /// user switched to an alternative). Reopening the catalog restores it —
    /// this is a plain read of the persisted [`Self::select_develop_version`]
    /// mapping.
    pub fn active_develop_version(&self, asset_id: AssetId) -> Result<DevelopVersion> {
        self.conn
            .query_row(
                r#"SELECT v.id, v.asset_id, v.ordinal, v.name, v.is_primary, v.current_develop_json
                   FROM asset_active_versions active
                   JOIN develop_versions v ON v.id = active.version_id
                   WHERE active.asset_id = ?1"#,
                params![asset_id],
                row_to_version,
            )
            .map_err(|error| match error {
                // A missing row here doesn't necessarily mean the *asset*
                // doesn't exist — it could exist with a broken/missing active
                // mapping (an integrity fault; see `check_deep`). Distinguish
                // the two so callers get a diagnosable error rather than a
                // misleading "asset not found" for a real, present asset.
                rusqlite::Error::QueryReturnedNoRows => {
                    match ensure_asset_exists(&self.conn, asset_id) {
                        Ok(()) => CatalogError::NoActiveDevelopVersion(asset_id),
                        Err(_) => CatalogError::AssetNotFound(asset_id),
                    }
                }
                other => other.into(),
            })
    }

    /// Select which Develop version is active for an asset. Does not touch
    /// History — switching the selection is not a Develop-state change.
    /// Rejects (no mutation) a `version_id` that does not belong to
    /// `asset_id`.
    pub fn select_develop_version(
        &self,
        asset_id: AssetId,
        version_id: DevelopVersionId,
    ) -> Result<()> {
        self.ensure_asset(asset_id)?;
        self.ensure_version_belongs_to_asset(asset_id, version_id)?;
        self.conn.execute(
            "UPDATE asset_active_versions SET version_id = ?2 WHERE asset_id = ?1",
            params![asset_id, version_id],
        )?;
        Ok(())
    }

    /// Create a new alternative Develop version from the currently active
    /// version's current state (not its History or Snapshots), then select it.
    /// One transaction: consume the next ordinal, copy the source's complete
    /// current Develop JSON, choose a unique default name (`Version N`, or the
    /// lowest available ` (2)`/` (3)`… suffix on a collision), insert the
    /// version row, append a `'Created from <source name>'` baseline History
    /// entry, and update the active mapping — all or nothing.
    pub fn create_develop_version(&self, asset_id: AssetId) -> Result<DevelopVersion> {
        let tx = self.conn.unchecked_transaction()?;
        ensure_asset_exists(&tx, asset_id)?;

        let (source_name, source_develop_json): (String, String) = tx
            .query_row(
                r#"SELECT v.name, v.current_develop_json
               FROM asset_active_versions active
               JOIN develop_versions v ON v.id = active.version_id
               WHERE active.asset_id = ?1"#,
                params![asset_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    CatalogError::NoActiveDevelopVersion(asset_id)
                }
                other => other.into(),
            })?;

        let ordinal: i64 = tx.query_row(
            "SELECT next_ordinal FROM develop_version_sequences WHERE asset_id = ?1",
            params![asset_id],
            |row| row.get(0),
        )?;
        tx.execute(
            "UPDATE develop_version_sequences SET next_ordinal = ?2 WHERE asset_id = ?1",
            params![asset_id, ordinal + 1],
        )?;

        let default_name = format!("Version {ordinal}");
        let (name, name_key) = unique_version_name(&tx, asset_id, &default_name)?;
        let created_at = utc_timestamp();
        tx.execute(
            r#"INSERT INTO develop_versions
               (asset_id, ordinal, name, name_key, is_primary,
                current_develop_json, created_at)
               VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)"#,
            params![
                asset_id,
                ordinal,
                name,
                name_key,
                source_develop_json,
                created_at
            ],
        )?;
        let new_version_id = tx.last_insert_rowid();

        tx.execute(
            r#"INSERT INTO develop_history
               (version_id, created_at, action_key, label, develop_json)
               VALUES (?1, ?2, 'create_version', ?3, ?4)"#,
            params![
                new_version_id,
                created_at,
                format!("Created from {source_name}"),
                source_develop_json,
            ],
        )?;

        tx.execute(
            "UPDATE asset_active_versions SET version_id = ?2 WHERE asset_id = ?1",
            params![asset_id, new_version_id],
        )?;

        let develop = DevelopSettings::from_json(&source_develop_json)?;
        tx.commit()?;
        Ok(DevelopVersion {
            id: new_version_id,
            asset_id,
            ordinal,
            name,
            is_primary: false,
            develop,
        })
    }

    /// Rename a Develop version, including Primary (its `is_primary` flag is
    /// unaffected). Collisions get the lowest available ` (2)`/` (3)`… suffix,
    /// case-insensitively (Unicode-lowercase, same trim normalization as
    /// snapshot names). Rejects a `version_id` that does not belong to
    /// `asset_id`.
    pub fn rename_develop_version(
        &self,
        asset_id: AssetId,
        version_id: DevelopVersionId,
        requested_name: &str,
    ) -> Result<DevelopVersion> {
        self.ensure_asset(asset_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let existing = tx
            .query_row(
                r#"SELECT id, asset_id, ordinal, name, is_primary, current_develop_json
                   FROM develop_versions WHERE id = ?1 AND asset_id = ?2"#,
                params![version_id, asset_id],
                row_to_version,
            )
            .optional()?;
        let existing = match existing {
            Some(existing) => existing,
            None => {
                return Err(version_owner_mismatch(&tx, asset_id, version_id)?
                    .unwrap_or(CatalogError::DevelopVersionNotFound(version_id)))
            }
        };

        let (_, requested_key) = normalized_version_name(requested_name);
        if requested_key == normalized_version_name(&existing.name).1 {
            tx.commit()?;
            return Ok(existing);
        }
        let (name, name_key) = unique_version_name(&tx, asset_id, requested_name)?;
        tx.execute(
            "UPDATE develop_versions SET name = ?3, name_key = ?4 WHERE id = ?1 AND asset_id = ?2",
            params![version_id, asset_id, name, name_key],
        )?;
        tx.commit()?;
        Ok(DevelopVersion { name, ..existing })
    }

    /// Delete an alternative Develop version. Primary cannot be deleted
    /// (rejected, no mutation). If the deleted version was active, the
    /// selection returns to Primary as part of the same transaction; deleting
    /// a non-active alternative leaves the current selection untouched.
    /// History and Snapshots for the deleted version cascade via their
    /// existing `ON DELETE CASCADE` on `version_id`. Rejects a `version_id`
    /// that does not belong to `asset_id`.
    pub fn delete_develop_version(
        &self,
        asset_id: AssetId,
        version_id: DevelopVersionId,
    ) -> Result<()> {
        self.ensure_asset(asset_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let is_primary: Option<bool> = tx
            .query_row(
                "SELECT is_primary FROM develop_versions WHERE id = ?1 AND asset_id = ?2",
                params![version_id, asset_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .map(|v| v != 0);
        let is_primary = match is_primary {
            Some(is_primary) => is_primary,
            None => {
                return Err(version_owner_mismatch(&tx, asset_id, version_id)?
                    .unwrap_or(CatalogError::DevelopVersionNotFound(version_id)))
            }
        };
        if is_primary {
            return Err(CatalogError::CannotDeletePrimaryVersion(version_id));
        }

        let active_version_id: DevelopVersionId = tx
            .query_row(
                "SELECT version_id FROM asset_active_versions WHERE asset_id = ?1",
                params![asset_id],
                |row| row.get(0),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    CatalogError::NoActiveDevelopVersion(asset_id)
                }
                other => other.into(),
            })?;
        if active_version_id == version_id {
            let primary_id: DevelopVersionId = tx.query_row(
                "SELECT id FROM develop_versions WHERE asset_id = ?1 AND is_primary = 1",
                params![asset_id],
                |row| row.get(0),
            )?;
            tx.execute(
                "UPDATE asset_active_versions SET version_id = ?2 WHERE asset_id = ?1",
                params![asset_id, primary_id],
            )?;
        }

        tx.execute(
            "DELETE FROM develop_versions WHERE id = ?1 AND asset_id = ?2",
            params![version_id, asset_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn ensure_asset(&self, asset_id: AssetId) -> Result<()> {
        ensure_asset_exists(&self.conn, asset_id)
    }

    /// Confirm `version_id` belongs to `asset_id`, returning the matching
    /// typed error otherwise (not-found vs. cross-asset mismatch). Used
    /// wherever a caller-supplied version id must be validated as a
    /// defense-in-depth check independent of the `asset_active_versions`
    /// composite foreign key (which only guards `select_develop_version`'s
    /// target column, and only when `PRAGMA foreign_keys = ON`).
    fn ensure_version_belongs_to_asset(
        &self,
        asset_id: AssetId,
        version_id: DevelopVersionId,
    ) -> Result<()> {
        match version_owner_mismatch(&self.conn, asset_id, version_id)? {
            None => Ok(()),
            Some(error) => Err(error),
        }
    }

    /// Durable History for one Develop version, newest first by integer id.
    pub fn develop_history(
        &self,
        version_id: DevelopVersionId,
    ) -> Result<Vec<DevelopHistoryEntry>> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM develop_versions WHERE id = ?1)",
            params![version_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(CatalogError::DevelopVersionNotFound(version_id));
        }
        let mut stmt = self.conn.prepare(
            r#"SELECT id, version_id, created_at, action_key, label,
                      develop_json, source_history_id
               FROM develop_history WHERE version_id = ?1 ORDER BY id DESC"#,
        )?;
        let rows = stmt.query_map(params![version_id], row_to_history_entry)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Persist one settled Develop action. Identical semantic states are a
    /// no-op; otherwise the History insert and current-state update commit
    /// atomically.
    pub fn commit_develop(
        &self,
        version_id: DevelopVersionId,
        settings: &DevelopSettings,
        action: DevelopAction,
    ) -> Result<Option<DevelopHistoryEntry>> {
        if let DevelopAction::RestoreHistory(history_id) = action {
            return self.restore_history(version_id, history_id).map(Some);
        }

        let develop_json = settings.to_json()?;
        let tx = self.conn.unchecked_transaction()?;
        let current_json: String = tx
            .query_row(
                "SELECT current_develop_json FROM develop_versions WHERE id = ?1",
                params![version_id],
                |row| row.get(0),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    CatalogError::DevelopVersionNotFound(version_id)
                }
                other => other.into(),
            })?;
        let previous = DevelopSettings::from_json(&current_json)?;
        if current_json == develop_json || previous == *settings {
            return Ok(None);
        }

        let (action_key, label) = action.describe(&previous, settings);
        let created_at = utc_timestamp();
        tx.execute(
            r#"INSERT INTO develop_history
               (version_id, created_at, action_key, label, develop_json)
               VALUES (?1, ?2, ?3, ?4, ?5)"#,
            params![version_id, created_at, action_key, label, develop_json],
        )?;
        let history_id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE develop_versions SET current_develop_json = ?2 WHERE id = ?1",
            params![version_id, develop_json],
        )?;
        tx.commit()?;
        Ok(Some(DevelopHistoryEntry {
            id: history_id,
            version_id,
            created_at,
            action_key: action_key.to_string(),
            label,
            develop: settings.clone(),
            source_history_id: None,
        }))
    }

    /// Apply one source recipe to the active Develop version of every target
    /// in one transaction. A missing target, serialization error, injected
    /// database failure, or cancellation rolls back every target and History
    /// row; duplicate ids are processed once in caller order.
    pub fn apply_develop_batch(
        &self,
        ids: &[AssetId],
        source: &DevelopSettings,
        scope: DevelopBatchScope,
    ) -> Result<DevelopBatchReport> {
        self.apply_develop_batch_with_control(ids, source, scope, |_| DevelopBatchControl::Continue)
    }

    /// Controllable form of [`Self::apply_develop_batch`]. `control` runs
    /// before each target with the committed-so-far count; returning Cancel
    /// aborts and rolls back the entire transaction.
    pub fn apply_develop_batch_with_control(
        &self,
        ids: &[AssetId],
        source: &DevelopSettings,
        scope: DevelopBatchScope,
        mut control: impl FnMut(DevelopBatchProgress) -> DevelopBatchControl,
    ) -> Result<DevelopBatchReport> {
        let mut seen = HashSet::new();
        let ids: Vec<AssetId> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        let total = ids.len();
        let tx = self.conn.unchecked_transaction()?;
        let mut history = Vec::new();
        let mut unchanged = 0;

        for (completed, asset_id) in ids.into_iter().enumerate() {
            if control(DevelopBatchProgress {
                completed,
                total,
                asset_id,
            }) == DevelopBatchControl::Cancel
            {
                return Err(CatalogError::DevelopBatchCancelled { completed, total });
            }

            let row: Option<(DevelopVersionId, String)> = tx
                .query_row(
                    r#"SELECT v.id, v.current_develop_json
                       FROM asset_active_versions active
                       JOIN develop_versions v ON v.id = active.version_id
                       WHERE active.asset_id = ?1"#,
                    params![asset_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((version_id, current_json)) = row else {
                let asset_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1)",
                    params![asset_id],
                    |row| row.get(0),
                )?;
                return Err(if asset_exists {
                    CatalogError::NoActiveDevelopVersion(asset_id)
                } else {
                    CatalogError::AssetNotFound(asset_id)
                });
            };

            let previous = DevelopSettings::from_json(&current_json)?;
            let mut next = previous.clone();
            scope.apply(source, &mut next);
            if next == previous {
                unchanged += 1;
                continue;
            }
            let develop_json = next.to_json()?;
            history.push(append_history_and_commit(
                &tx,
                version_id,
                "apply_batch",
                "Applied Develop settings from selection".to_string(),
                develop_json,
                next,
                None,
            )?);
        }

        tx.commit()?;
        Ok(DevelopBatchReport {
            total,
            changed: history.len(),
            unchanged,
            history,
        })
    }

    /// Restore one complete History snapshot and append a distinct newest
    /// restoration event without deleting or reordering any existing rows.
    pub fn restore_history(
        &self,
        version_id: DevelopVersionId,
        history_id: DevelopHistoryId,
    ) -> Result<DevelopHistoryEntry> {
        let tx = self.conn.unchecked_transaction()?;
        let source = tx
            .query_row(
                "SELECT version_id, label, develop_json FROM develop_history WHERE id = ?1",
                params![history_id],
                |row| {
                    Ok((
                        row.get::<_, DevelopVersionId>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    CatalogError::DevelopHistoryNotFound(history_id)
                }
                other => other.into(),
            })?;
        if source.0 != version_id {
            return Err(CatalogError::DevelopHistoryVersionMismatch {
                history_id,
                requested_version_id: version_id,
                actual_version_id: source.0,
            });
        }

        let develop = DevelopSettings::from_json(&source.2)?;
        let label = format!("Restored: {}", source.1);
        let entry = append_history_and_commit(
            &tx,
            version_id,
            "restore_history",
            label,
            source.2,
            develop,
            Some(history_id),
        )?;
        tx.commit()?;
        Ok(entry)
    }

    /// Named snapshots for one Develop version, newest first by integer id.
    pub fn develop_snapshots(&self, version_id: DevelopVersionId) -> Result<Vec<DevelopSnapshot>> {
        self.ensure_version(version_id)?;
        let mut stmt = self.conn.prepare(
            r#"SELECT id, version_id, name, created_at, develop_json, source_history_id
               FROM develop_snapshots WHERE version_id = ?1 ORDER BY id DESC"#,
        )?;
        let rows = stmt.query_map(params![version_id], row_to_snapshot)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Create a named snapshot from the current state or one History state.
    pub fn create_snapshot(
        &self,
        version_id: DevelopVersionId,
        source: SnapshotSource,
        requested_name: &str,
    ) -> Result<DevelopSnapshot> {
        let tx = self.conn.unchecked_transaction()?;
        let (develop_json, source_history_id) = match source {
            SnapshotSource::Current => (
                tx.query_row(
                    "SELECT current_develop_json FROM develop_versions WHERE id = ?1",
                    params![version_id],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|error| match error {
                    rusqlite::Error::QueryReturnedNoRows => {
                        CatalogError::DevelopVersionNotFound(version_id)
                    }
                    other => other.into(),
                })?,
                None,
            ),
            SnapshotSource::History(history_id) => {
                let source = tx
                    .query_row(
                        "SELECT version_id, develop_json FROM develop_history WHERE id = ?1",
                        params![history_id],
                        |row| Ok((row.get::<_, DevelopVersionId>(0)?, row.get::<_, String>(1)?)),
                    )
                    .map_err(|error| match error {
                        rusqlite::Error::QueryReturnedNoRows => {
                            CatalogError::DevelopHistoryNotFound(history_id)
                        }
                        other => other.into(),
                    })?;
                if source.0 != version_id {
                    return Err(CatalogError::DevelopSnapshotHistoryVersionMismatch {
                        history_id,
                        requested_version_id: version_id,
                        actual_version_id: source.0,
                    });
                }
                (source.1, Some(history_id))
            }
        };
        let develop = DevelopSettings::from_json(&develop_json)?;
        let (name, name_key) = unique_snapshot_name(&tx, version_id, requested_name)?;
        let created_at = utc_timestamp();
        tx.execute(
            r#"INSERT INTO develop_snapshots
               (version_id, name, name_key, created_at, develop_json, source_history_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)"#,
            params![
                version_id,
                name,
                name_key,
                created_at,
                develop_json,
                source_history_id,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(DevelopSnapshot {
            id,
            version_id,
            name,
            created_at,
            develop,
            source_history_id,
        })
    }

    /// Rename a snapshot without changing its immutable state or History.
    pub fn rename_snapshot(
        &self,
        version_id: DevelopVersionId,
        snapshot_id: DevelopSnapshotId,
        requested_name: &str,
    ) -> Result<DevelopSnapshot> {
        self.ensure_version(version_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let existing = tx
            .query_row(
                r#"SELECT id, version_id, name, created_at, develop_json, source_history_id
                   FROM develop_snapshots WHERE id = ?1 AND version_id = ?2"#,
                params![snapshot_id, version_id],
                row_to_snapshot,
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    CatalogError::DevelopSnapshotNotFound(snapshot_id)
                }
                other => other.into(),
            })?;
        let (_, name_key) = normalized_snapshot_name(requested_name);
        if name_key == normalized_snapshot_name(&existing.name).1 {
            tx.commit()?;
            return Ok(existing);
        }
        let (name, name_key) = unique_snapshot_name(&tx, version_id, requested_name)?;
        tx.execute(
            "UPDATE develop_snapshots SET name = ?3, name_key = ?4 WHERE id = ?1 AND version_id = ?2",
            params![snapshot_id, version_id, name, name_key],
        )?;
        tx.commit()?;
        Ok(DevelopSnapshot { name, ..existing })
    }

    /// Delete a snapshot without changing current Develop state or History.
    pub fn delete_snapshot(
        &self,
        version_id: DevelopVersionId,
        snapshot_id: DevelopSnapshotId,
    ) -> Result<()> {
        self.ensure_version(version_id)?;
        let changed = self.conn.execute(
            "DELETE FROM develop_snapshots WHERE id = ?1 AND version_id = ?2",
            params![snapshot_id, version_id],
        )?;
        if changed == 0 {
            return Err(CatalogError::DevelopSnapshotNotFound(snapshot_id));
        }
        Ok(())
    }

    /// Restore one complete snapshot and append exactly one newest History row.
    pub fn restore_snapshot(
        &self,
        version_id: DevelopVersionId,
        snapshot_id: DevelopSnapshotId,
    ) -> Result<DevelopHistoryEntry> {
        self.ensure_version(version_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let (name, develop_json): (String, String) = tx
            .query_row(
                "SELECT name, develop_json FROM develop_snapshots WHERE id = ?1 AND version_id = ?2",
                params![snapshot_id, version_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    CatalogError::DevelopSnapshotNotFound(snapshot_id)
                }
                other => other.into(),
            })?;
        let develop = DevelopSettings::from_json(&develop_json)?;
        let label = format!("Restored snapshot: {name}");
        let entry = append_history_and_commit(
            &tx,
            version_id,
            "restore_snapshot",
            label,
            develop_json,
            develop,
            None,
        )?;
        tx.commit()?;
        Ok(entry)
    }

    fn ensure_version(&self, version_id: DevelopVersionId) -> Result<()> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM develop_versions WHERE id = ?1)",
            params![version_id],
            |row| row.get(0),
        )?;
        if exists {
            Ok(())
        } else {
            Err(CatalogError::DevelopVersionNotFound(version_id))
        }
    }

    // ---- mutations -------------------------------------------------------

    /// Compatibility wrapper for callers that still address Develop state by
    /// asset rather than by version id. Targets the asset's *currently
    /// selected* version (Primary unless the user switched to an alternative;
    /// #276), matching what [`Self::get`]/[`Asset::develop`] read for the same
    /// asset. The durable event remains truthful.
    pub fn update_develop(&self, id: AssetId, settings: &DevelopSettings) -> Result<()> {
        let version = self.active_develop_version(id)?;
        self.commit_develop(version.id, settings, DevelopAction::ExternalUpdate)?;
        Ok(())
    }

    pub fn set_rating(&self, id: AssetId, rating: u8) -> Result<()> {
        let rating = rating.min(5) as i64;
        self.exec_update(id, "rating = ?2", params![id, rating])
    }

    pub fn set_flag(&self, id: AssetId, flag: Flag) -> Result<()> {
        self.exec_update(id, "flag = ?2", params![id, flag.as_i64()])
    }

    pub fn set_label(&self, id: AssetId, label: ColorLabel) -> Result<()> {
        self.exec_update(id, "label = ?2", params![id, label.as_str()])
    }

    pub fn set_notes(&self, id: AssetId, notes: Option<&str>) -> Result<()> {
        self.exec_update(id, "notes = ?2", params![id, notes])
    }

    pub fn set_missing(&self, id: AssetId, missing: bool) -> Result<()> {
        self.exec_update(id, "missing = ?2", params![id, missing as i64])
    }

    /// Drop an asset from the catalog. Its tag links go with it, and the row's
    /// cull/develop state (stored inline on the row) with it too. This does
    /// **not** touch the file on disk — the caller decides whether to unlink
    /// it, guided by [`Removed::other_refs`] so a file shared by several roll
    /// frames is only ever removed once its last frame is gone.
    pub fn remove_asset(&self, id: AssetId) -> Result<Removed> {
        let path: String = self
            .conn
            .query_row("SELECT path FROM assets WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => CatalogError::AssetNotFound(id),
                other => other.into(),
            })?;
        // Tag links cascade under `PRAGMA foreign_keys = ON`, but delete them
        // explicitly so removal is correct even where enforcement is off (e.g.
        // an in-memory connection opened without the pragma).
        self.conn
            .execute("DELETE FROM asset_tags WHERE asset_id = ?1", params![id])?;
        self.conn
            .execute("DELETE FROM assets WHERE id = ?1", params![id])?;
        let other_refs: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE path = ?1",
            params![path],
            |r| r.get(0),
        )?;
        Ok(Removed {
            path: PathBuf::from(path),
            other_refs: other_refs as usize,
        })
    }

    /// Re-point an asset to a new original location and clear its `missing`
    /// flag. Used by [`crate::rescan::relink`] once a moved/renamed file is
    /// matched by content hash; `filename` is refreshed from the new path. The
    /// content hash is unchanged (same bytes), so this stays non-destructive.
    pub fn relink_path(&self, id: AssetId, new_path: &Path) -> Result<()> {
        let filename = new_path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        self.exec_update(
            id,
            "path = ?2, filename = ?3, missing = 0",
            params![id, new_path.to_string_lossy(), filename],
        )
    }

    fn exec_update(&self, id: AssetId, set_clause: &str, p: impl rusqlite::Params) -> Result<()> {
        let n = self
            .conn
            .execute(&format!("UPDATE assets SET {set_clause} WHERE id = ?1"), p)?;
        if n == 0 {
            return Err(crate::error::CatalogError::AssetNotFound(id));
        }
        Ok(())
    }

    // ---- tags ------------------------------------------------------------

    pub fn add_tag(&self, id: AssetId, tag: &str) -> Result<()> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Ok(());
        }
        self.conn
            .execute("INSERT OR IGNORE INTO tags(name) VALUES (?1)", params![tag])?;
        let tag_id: i64 =
            self.conn
                .query_row("SELECT id FROM tags WHERE name = ?1", params![tag], |r| {
                    r.get(0)
                })?;
        self.conn.execute(
            "INSERT OR IGNORE INTO asset_tags(asset_id, tag_id) VALUES (?1, ?2)",
            params![id, tag_id],
        )?;
        Ok(())
    }

    pub fn remove_tag(&self, id: AssetId, tag: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM asset_tags WHERE asset_id = ?1 AND tag_id =
                (SELECT id FROM tags WHERE name = ?2)",
            params![id, tag.trim()],
        )?;
        Ok(())
    }

    pub fn tags_for(&self, id: AssetId) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.name FROM tags t
             JOIN asset_tags at ON at.tag_id = t.id
             WHERE at.asset_id = ?1 ORDER BY t.name",
        )?;
        let rows = stmt.query_map(params![id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Every tag in the catalog with how many assets carry it, sorted by name.
    /// A tag can have a zero count: removing its last asset (`remove_tag`)
    /// deletes only the `asset_tags` join, leaving the `tags` row itself, so
    /// the manage-tags UI can surface (and clean up) orphaned tag rows.
    pub fn list_tags(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.name, COUNT(at.asset_id) FROM tags t
             LEFT JOIN asset_tags at ON at.tag_id = t.id
             GROUP BY t.id ORDER BY t.name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Delete a tag from every asset that carries it. Case-insensitive match
    /// on `name`, matching the rest of the tag system. `asset_tags` rows
    /// cascade off the `tags` delete, so this is a single statement.
    pub fn delete_tag(&self, name: &str) -> Result<()> {
        let n = self.conn.execute(
            "DELETE FROM tags WHERE name = ?1 COLLATE NOCASE",
            params![name.trim()],
        )?;
        if n == 0 {
            return Err(crate::error::CatalogError::TagNotFound(name.to_string()));
        }
        Ok(())
    }

    /// Rename a tag across every asset that carries it. If `new` (trimmed)
    /// case-insensitively matches a *different* existing tag, this merges:
    /// every asset tagged `old` becomes tagged with the existing target
    /// instead (deduped, since `asset_tags`'s primary key is
    /// `(asset_id, tag_id)`), and the now-empty `old` row is removed. If `new`
    /// differs from `old` only in case, the row's stored spelling is updated
    /// in place. Otherwise it's a plain rename. Runs in a transaction since
    /// the merge path is multiple statements that must commit atomically.
    pub fn rename_tag(&self, old: &str, new: &str) -> Result<()> {
        let old = old.trim();
        let new = new.trim();
        if new.is_empty() {
            return Err(crate::error::CatalogError::EmptyTagName);
        }
        if old.eq_ignore_ascii_case(new) && old == new {
            return Ok(());
        }

        let tx = self.conn.unchecked_transaction()?;
        let old_id: i64 = tx
            .query_row(
                "SELECT id FROM tags WHERE name = ?1 COLLATE NOCASE",
                params![old],
                |r| r.get(0),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    crate::error::CatalogError::TagNotFound(old.to_string())
                }
                other => other.into(),
            })?;

        let existing_target: Option<i64> = tx
            .query_row(
                "SELECT id FROM tags WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![new, old_id],
                |r| r.get(0),
            )
            .optional()?;

        match existing_target {
            Some(target_id) => {
                tx.execute(
                    "INSERT OR IGNORE INTO asset_tags(asset_id, tag_id)
                     SELECT asset_id, ?1 FROM asset_tags WHERE tag_id = ?2",
                    params![target_id, old_id],
                )?;
                tx.execute("DELETE FROM tags WHERE id = ?1", params![old_id])?;
            }
            None => {
                tx.execute(
                    "UPDATE tags SET name = ?1 WHERE id = ?2",
                    params![new, old_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---- row mapping -----------------------------------------------------

    fn attach_tags(&self, mut asset: Option<Asset>) -> Result<Option<Asset>> {
        if let Some(a) = asset.as_mut() {
            a.cull.tags = self.tags_for(a.id)?;
        }
        Ok(asset)
    }

    /// Map a row (selected with [`COLS`]) into an [`Asset`]. Tags are not loaded
    /// here — callers attach them separately.
    fn row_to_asset(&self, r: &Row) -> rusqlite::Result<Asset> {
        let metadata_json: String = r.get("metadata_json")?;
        let develop_json: String = r.get("develop_json")?;
        let label_str: String = r.get("label")?;
        let path_str: String = r.get("path")?;

        let metadata: ImageMetadata =
            serde_json::from_str(&metadata_json).map_err(|e| from_serde("metadata_json", e))?;
        let develop =
            DevelopSettings::from_json(&develop_json).map_err(|e| from_serde("develop_json", e))?;

        Ok(Asset {
            id: r.get("id")?,
            path: PathBuf::from(path_str),
            frame_index: r.get::<_, i64>("frame_index")? as u32,
            filename: r.get("filename")?,
            content_hash: r.get("content_hash")?,
            file_size: r.get::<_, i64>("file_size")? as u64,
            imported_at: r.get("imported_at")?,
            import_id: r.get("import_id")?,
            captured_at: r.get("captured_at")?,
            metadata,
            develop,
            cull: CullState {
                rating: r.get::<_, i64>("rating")?.clamp(0, 5) as u8,
                flag: Flag::from_i64(r.get("flag")?),
                label: ColorLabel::parse(&label_str).unwrap_or(ColorLabel::None),
                tags: Vec::new(),
                notes: r.get("notes")?,
            },
            missing: r.get::<_, i64>("missing")? != 0,
            hidden: r.get::<_, i64>("hidden")? != 0,
            versions: VersionSummary {
                active_version_id: r.get("active_version_id")?,
                active_version_name: r.get("active_version_name")?,
                active_is_primary: r.get::<_, i64>("active_is_primary")? != 0,
                active_ordinal: r.get("active_ordinal")?,
                version_count: r.get::<_, i64>("version_count")? as usize,
            },
        })
    }
}

/// `FROM` clause shared by all asset SELECTs, resolving each asset's Develop
/// state through its *currently selected* version (#276) rather than always
/// Primary. `asset_active_versions` is an inner join deliberately: every asset
/// must have exactly one active-version row (written atomically with the
/// asset itself in [`Catalog::insert_asset`], and by the v5->v6 migration for
/// pre-existing assets), so a missing mapping is a genuine integrity fault,
/// not a normal state to silently tolerate — see
/// [`crate::integrity::check_deep`]'s `asset_active_versions` validation.
/// `version_count` is a scalar subquery so every asset SELECT can populate
/// [`crate::model::VersionSummary`] without a second round-trip per asset.
const ASSET_FROM: &str = "assets \
    JOIN asset_active_versions AS active_mapping ON active_mapping.asset_id = assets.id \
    JOIN develop_versions AS active_version ON active_version.id = active_mapping.version_id";
const COLS: &str = "assets.id AS id, assets.path AS path, assets.frame_index AS frame_index, \
                    assets.filename AS filename, assets.content_hash AS content_hash, \
                    assets.file_size AS file_size, assets.imported_at AS imported_at, \
                    assets.captured_at AS captured_at, assets.metadata_json AS metadata_json, \
                    active_version.current_develop_json AS develop_json, \
                    assets.rating AS rating, assets.flag AS flag, assets.label AS label, \
                    assets.notes AS notes, assets.missing AS missing, assets.import_id AS import_id, \
                    assets.hidden AS hidden, \
                    active_version.id AS active_version_id, \
                    active_version.name AS active_version_name, \
                    active_version.is_primary AS active_is_primary, \
                    active_version.ordinal AS active_ordinal, \
                    (SELECT COUNT(*) FROM develop_versions dv WHERE dv.asset_id = assets.id) \
                        AS version_count";

/// Build the SQL `WHERE` fragment (without the `WHERE` keyword) plus its bound
/// parameters for the predicates that map onto columns or the metadata JSON.
///
/// The `folder` and `edited` predicates are deliberately *not* pushed: folder
/// membership follows non-trivial path logic ([`crate::query::FolderFilter`]),
/// and "edited" means the develop JSON differs from the identity — neither maps
/// cleanly to an indexed column. They're applied in memory by `QuerySpec::apply`.
/// String matches use `NOCASE`, which is ASCII-case-insensitive and so agrees
/// with the in-memory `eq_ignore_ascii_case`.
fn build_where(f: &crate::query::Filter) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();

    if let Some(min) = f.min_rating {
        clauses.push("rating >= ?".to_string());
        params.push(Value::Integer(min as i64));
    }
    if let Some(flag) = f.flag {
        clauses.push("flag = ?".to_string());
        params.push(Value::Integer(flag.as_i64()));
    }
    if let Some(label) = f.label {
        clauses.push("label = ?".to_string());
        params.push(Value::Text(label.as_str().to_string()));
    }
    if let Some(tag) = &f.tag {
        clauses.push(
            "EXISTS (SELECT 1 FROM asset_tags at JOIN tags t ON t.id = at.tag_id \
             WHERE at.asset_id = assets.id AND t.name = ? COLLATE NOCASE)"
                .to_string(),
        );
        params.push(Value::Text(tag.clone()));
    }
    if let Some(make) = &f.make {
        clauses.push("json_extract(metadata_json, '$.make') = ? COLLATE NOCASE".to_string());
        params.push(Value::Text(make.clone()));
    }
    if let Some(model) = &f.model {
        clauses.push("json_extract(metadata_json, '$.model') = ? COLLATE NOCASE".to_string());
        params.push(Value::Text(model.clone()));
    }
    if let Some(missing) = f.missing {
        clauses.push("missing = ?".to_string());
        params.push(Value::Integer(missing as i64));
    }
    if let Some(import) = &f.import {
        match import {
            crate::query::ImportFilter::Known(id) => {
                clauses.push("import_id = ?".to_string());
                params.push(Value::Integer(*id));
            }
            crate::query::ImportFilter::Untracked => {
                clauses.push("import_id IS NULL".to_string());
            }
        }
    }

    (clauses.join(" AND "), params)
}

/// The SQL `ORDER BY` fragment for a sort SQLite can reproduce byte-for-byte
/// against the in-memory comparator, or `None` for sorts that must run in memory
/// (filename is Unicode-lowercased; ISO / focal length live in the metadata
/// JSON). `None` sort = the default `all_assets` order.
///
/// The filename tie-break uses the column's default `BINARY` collation, which
/// equals Rust's `str` byte ordering; SQLite orders NULLs first on `ASC` / last
/// on `DESC`, matching `Option::cmp` (`None < Some`) and its reversal.
fn pushable_order(
    sort: Option<(crate::query::SortKey, crate::query::SortOrder)>,
) -> Option<&'static str> {
    use crate::query::SortKey::*;
    use crate::query::SortOrder::{Asc, Desc};
    Some(match sort {
        None => "captured_at IS NULL, captured_at, filename",
        Some((CaptureTime, Asc)) => "captured_at ASC, filename ASC",
        Some((CaptureTime, Desc)) => "captured_at DESC, filename DESC",
        Some((ImportTime, Asc)) => "imported_at ASC, filename ASC",
        Some((ImportTime, Desc)) => "imported_at DESC, filename DESC",
        Some((Rating, Asc)) => "rating ASC, filename ASC",
        Some((Rating, Desc)) => "rating DESC, filename DESC",
        Some((Filename, _)) | Some((Iso, _)) | Some((FocalLength, _)) => return None,
    })
}

/// Append one newest History row for a restore (from either History or a
/// Snapshot) and update the version's current state, within `tx`. Shared by
/// [`Catalog::restore_history`] and [`Catalog::restore_snapshot`] so both
/// restore paths commit through one transactional sequence.
fn append_history_and_commit(
    tx: &Transaction,
    version_id: DevelopVersionId,
    action_key: &str,
    label: String,
    develop_json: String,
    develop: DevelopSettings,
    source_history_id: Option<DevelopHistoryId>,
) -> Result<DevelopHistoryEntry> {
    let created_at = utc_timestamp();
    tx.execute(
        r#"INSERT INTO develop_history
           (version_id, created_at, action_key, label, develop_json, source_history_id)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6)"#,
        params![
            version_id,
            created_at,
            action_key,
            label,
            develop_json,
            source_history_id,
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "UPDATE develop_versions SET current_develop_json = ?2 WHERE id = ?1",
        params![version_id, develop_json],
    )?;
    Ok(DevelopHistoryEntry {
        id,
        version_id,
        created_at,
        action_key: action_key.to_string(),
        label,
        develop,
        source_history_id,
    })
}

/// Trim + fallback + Unicode-lowercase `name_key` normalization shared by
/// every named-thing-per-scope naming scheme in the catalog: Develop
/// snapshots (#275, scoped by `version_id`) and Develop versions (#276,
/// scoped by `asset_id`). `fallback` is substituted for a blank/whitespace-only
/// request (e.g. `"Snapshot"`, `"Version"`).
fn normalized_scoped_name(requested_name: &str, fallback: &'static str) -> (String, String) {
    let name = requested_name.trim();
    let name = if name.is_empty() { fallback } else { name };
    (name.to_string(), name.to_lowercase())
}

fn normalized_snapshot_name(requested_name: &str) -> (String, String) {
    normalized_scoped_name(requested_name, "Snapshot")
}

/// Find the lowest available ` (2)`, ` (3)`, … suffix for `requested_name`
/// within one scope (case-insensitively, Unicode-lowercase), shared by
/// [`unique_snapshot_name`] and [`unique_version_name`]: both need "the
/// lowest free numeric suffix among sibling name_keys in table `table`,
/// filtered to `scope_column = scope_id`" and differ only in which table/scope
/// that is.
fn unique_scoped_name(
    conn: &Connection,
    table: &str,
    scope_column: &str,
    scope_id: i64,
    requested_name: &str,
    fallback: &'static str,
) -> Result<(String, String)> {
    let (base, _) = normalized_scoped_name(requested_name, fallback);
    let sql =
        format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {scope_column} = ?1 AND name_key = ?2)");
    for suffix in 1.. {
        let name = if suffix == 1 {
            base.clone()
        } else {
            format!("{base} ({suffix})")
        };
        let name_key = name.to_lowercase();
        let taken: bool = conn.query_row(&sql, params![scope_id, name_key], |row| row.get(0))?;
        if !taken {
            return Ok((name, name_key));
        }
    }
    unreachable!("scoped-name suffix search exhausted i64")
}

fn unique_snapshot_name(
    conn: &Connection,
    version_id: DevelopVersionId,
    requested_name: &str,
) -> Result<(String, String)> {
    unique_scoped_name(
        conn,
        "develop_snapshots",
        "version_id",
        version_id,
        requested_name,
        "Snapshot",
    )
}

fn row_to_snapshot(row: &Row) -> rusqlite::Result<DevelopSnapshot> {
    let develop_json: String = row.get(4)?;
    Ok(DevelopSnapshot {
        id: row.get(0)?,
        version_id: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        develop: DevelopSettings::from_json(&develop_json)
            .map_err(|error| from_serde("develop_snapshots.develop_json", error))?,
        source_history_id: row.get(5)?,
    })
}

fn row_to_history_entry(row: &Row) -> rusqlite::Result<DevelopHistoryEntry> {
    let develop_json: String = row.get(5)?;
    Ok(DevelopHistoryEntry {
        id: row.get(0)?,
        version_id: row.get(1)?,
        created_at: row.get(2)?,
        action_key: row.get(3)?,
        label: row.get(4)?,
        develop: DevelopSettings::from_json(&develop_json)
            .map_err(|error| from_serde("develop_history.develop_json", error))?,
        source_history_id: row.get(6)?,
    })
}

fn utc_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Trim + fallback + Unicode-lowercase `name_key`, the exact same
/// normalization [`normalized_snapshot_name`] uses for snapshots (#275), via
/// the shared [`normalized_scoped_name`] — so version and snapshot names
/// collide under identical rules.
fn normalized_version_name(requested_name: &str) -> (String, String) {
    normalized_scoped_name(requested_name, "Version")
}

/// Find the lowest available ` (2)`, ` (3)`, … suffix for `requested_name`
/// among this asset's version names (case-insensitively, Unicode-lowercase),
/// via the same [`unique_scoped_name`] collision search [`unique_snapshot_name`]
/// uses for snapshots.
fn unique_version_name(
    conn: &Connection,
    asset_id: AssetId,
    requested_name: &str,
) -> Result<(String, String)> {
    unique_scoped_name(
        conn,
        "develop_versions",
        "asset_id",
        asset_id,
        requested_name,
        "Version",
    )
}

/// Check that `asset_id` exists, against either a live connection or an
/// in-progress transaction (both deref to [`Connection`]).
fn ensure_asset_exists(conn: &Connection, asset_id: AssetId) -> Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1)",
        params![asset_id],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(CatalogError::AssetNotFound(asset_id))
    }
}

fn row_to_version(row: &Row) -> rusqlite::Result<DevelopVersion> {
    let develop_json: String = row.get(5)?;
    Ok(DevelopVersion {
        id: row.get(0)?,
        asset_id: row.get(1)?,
        ordinal: row.get(2)?,
        name: row.get(3)?,
        is_primary: row.get::<_, i64>(4)? != 0,
        develop: DevelopSettings::from_json(&develop_json)
            .map_err(|error| from_serde("develop_versions.current_develop_json", error))?,
    })
}

/// Distinguish "no such version at all" from "version exists but belongs to
/// a different asset" for a caller-supplied `(asset_id, version_id)` pair.
/// Returns `Ok(None)` when `version_id` genuinely belongs to `asset_id`,
/// `Ok(Some(error))` with the specific typed mismatch/not-found error
/// otherwise. Shared by [`Catalog::ensure_version_belongs_to_asset`] (checked
/// up front, against either a live connection or an in-progress transaction —
/// both deref to [`Connection`]) and callers that already know the direct
/// `id = ? AND asset_id = ?` lookup came back empty and need to know which of
/// the two error cases applies.
fn version_owner_mismatch(
    conn: &Connection,
    asset_id: AssetId,
    version_id: DevelopVersionId,
) -> Result<Option<CatalogError>> {
    let owner: Option<AssetId> = conn
        .query_row(
            "SELECT asset_id FROM develop_versions WHERE id = ?1",
            params![version_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match owner {
        None => Some(CatalogError::DevelopVersionNotFound(version_id)),
        Some(actual) if actual != asset_id => Some(CatalogError::DevelopVersionAssetMismatch {
            version_id,
            requested_asset_id: asset_id,
            actual_asset_id: actual,
        }),
        Some(_) => None,
    })
}

fn from_serde(field: &str, e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{field}: {e}"),
        )),
    )
}
