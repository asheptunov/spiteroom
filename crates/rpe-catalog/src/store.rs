//! SQLite-backed persistence for the catalog. Originals are never modified; this
//! store holds pointers to them plus cached metadata, non-destructive develop
//! settings, and cull state.

use std::path::{Path, PathBuf};

use rpe_core::{DevelopSettings, ImageMetadata};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::backup::{self, BackupInfo, BackupReason};
use crate::error::{CatalogError, Result};
use crate::integrity::{self, IntegrityReport};
use crate::model::{Asset, AssetId, ColorLabel, CullState, Flag};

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
}

/// Current catalog schema version, stored in SQLite's `PRAGMA user_version`.
/// v0 = the original unversioned schema (one asset per file, `path` UNIQUE);
/// v1 = roll-file support (`frame_index` column, `UNIQUE(path, frame_index)`).
pub const SCHEMA_VERSION: i32 = 1;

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
    fn init_schema(&self) -> Result<OpenReport> {
        self.conn
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        let version: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let mut report = OpenReport::default();
        match version {
            0 => {
                let has_assets: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='assets')",
                    [],
                    |r| r.get(0),
                )?;
                if has_assets {
                    // Non-empty legacy catalog: back up before migrating.
                    // In-memory catalogs (no path) skip this — nothing to
                    // back up to, and tests use them throughout.
                    if let Some(path) = &self.path {
                        let info =
                            backup::perform_backup(&self.conn, path, BackupReason::PreMigration)?;
                        report.premigration_backup = Some(info);
                    }
                    self.migrate_v0_to_v1()?;
                    report.migrated_from = Some(0);
                } else {
                    self.create_schema()?;
                }
                self.conn
                    .execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
            }
            SCHEMA_VERSION => {}
            newer => return Err(CatalogError::SchemaTooNew(newer, SCHEMA_VERSION)),
        }

        let quick = self.check_quick()?;
        if !quick.is_clean() {
            return Err(CatalogError::IntegrityFailed(quick));
        }

        report.scheduled_backup = self.maybe_scheduled_backup();
        Ok(report)
    }

    /// The current (v1) schema, created fresh.
    fn create_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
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
                develop_json  TEXT NOT NULL,
                rating        INTEGER NOT NULL DEFAULT 0,
                flag          INTEGER NOT NULL DEFAULT 0,
                label         TEXT NOT NULL DEFAULT 'none',
                notes         TEXT,
                missing       INTEGER NOT NULL DEFAULT 0,
                UNIQUE (path, frame_index)
            );

            CREATE INDEX IF NOT EXISTS idx_assets_hash     ON assets(content_hash);
            CREATE INDEX IF NOT EXISTS idx_assets_captured ON assets(captured_at);
            CREATE INDEX IF NOT EXISTS idx_assets_rating   ON assets(rating);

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
        self.conn.execute(
            r#"INSERT INTO assets
               (path, frame_index, filename, content_hash, file_size, imported_at,
                captured_at, metadata_json, develop_json)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"#,
            params![
                a.path.to_string_lossy(),
                a.frame_index,
                a.filename,
                a.content_hash,
                a.file_size as i64,
                imported_at,
                a.captured_at,
                metadata_json,
                develop_json,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn find_by_path(&self, path: impl AsRef<Path>) -> Result<Option<Asset>> {
        let path = path.as_ref().to_string_lossy().to_string();
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM assets WHERE path = ?1"),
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
                &format!("SELECT {COLS} FROM assets WHERE content_hash = ?1"),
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
                &format!("SELECT {COLS} FROM assets WHERE content_hash = ?1 AND frame_index = ?2"),
                params![hash, frame_index],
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
                &format!("SELECT {COLS} FROM assets WHERE id = ?1"),
                params![id],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    /// All assets, capture-time ascending (nulls last), then filename.
    pub fn all_assets(&self) -> Result<Vec<Asset>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM assets ORDER BY captured_at IS NULL, captured_at, filename"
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

    // ---- mutations -------------------------------------------------------

    pub fn update_develop(&self, id: AssetId, settings: &DevelopSettings) -> Result<()> {
        let json = settings.to_json()?;
        self.exec_update(id, "develop_json = ?2", params![id, json])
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
        })
    }
}

/// Column list shared by all asset SELECTs so [`Catalog::row_to_asset`] can use
/// names consistently.
const COLS: &str = "id, path, frame_index, filename, content_hash, file_size, imported_at, \
                    captured_at, metadata_json, develop_json, rating, flag, label, \
                    notes, missing";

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
