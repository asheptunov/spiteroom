//! Upgrades older catalogs one committed step at a time. Each step moves
//! `user_version` in the same transaction as its changes, so an upgrade that
//! stops part way resumes from the last finished step instead of repeating one.

use rusqlite::Connection;

use crate::backup::{self, BackupReason};
use crate::error::Result;
use crate::store::{OpenReport, SCHEMA_VERSION};

/// Where an upgrade has got to. Each point is safe to stop at; tests use them
/// to interrupt the upgrade or to make its backup fail.
#[cfg_attr(not(test), allow(dead_code))] // Only tests read the payloads.
pub(crate) enum Boundary<'a> {
    /// The destination of the mandatory backup, before anything is copied.
    BackupDestination(&'a Connection),
    BackedUp,
    /// The step that reaches this format has committed.
    Step(i32),
    CollectionsInstalled,
    Stamped,
}

pub(crate) type Observer<'a> = dyn FnMut(Boundary<'_>) -> Result<()> + 'a;

/// Brings a catalog at `version` up to [`SCHEMA_VERSION`].
pub(crate) fn upgrade(
    db: &Connection,
    path: Option<&std::path::Path>,
    version: i32,
    observe: &mut Observer<'_>,
) -> Result<OpenReport> {
    let mut report = OpenReport::default();
    let has_assets: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='assets')",
        [],
        |r| r.get(0),
    )?;
    if has_assets {
        // Non-empty legacy catalog: back up before migrating. In-memory
        // catalogs (no path) skip this — nothing to back up to, and
        // tests use them throughout.
        if let Some(path) = path {
            let info = backup::perform_backup_with(
                db,
                path,
                BackupReason::PreMigration,
                |copy| observe(Boundary::BackupDestination(copy)),
                None,
            )?;
            report.premigration_backup = Some(info);
            observe(Boundary::BackedUp)?;
        }
        let steps = [
            migrate_v0_to_v1,
            migrate_v1_to_v2,
            migrate_v2_to_v3,
            migrate_v3_to_v4,
            migrate_v4_to_v5,
            migrate_v5_to_v6,
            migrate_v6_to_v7,
        ];
        for (reached, step) in (1..).zip(steps) {
            if version < reached {
                step(db)?;
                observe(Boundary::Step(reached))?;
            }
        }
        report.migrated_from = Some(version);
    } else {
        crate::schema::create(db)?;
    }
    crate::collections::install(db)?;
    observe(Boundary::CollectionsInstalled)?;
    db.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    observe(Boundary::Stamped)?;
    Ok(report)
}

/// v0 → v1: add `frame_index` and relax `path UNIQUE` to
/// `UNIQUE(path, frame_index)`. SQLite can't alter constraints in place, so
/// the assets table is rebuilt and rows copied (ids preserved — `asset_tags`
/// references stay valid). Every pre-roll asset is frame 0 of its file.
fn migrate_v0_to_v1(db: &Connection) -> Result<()> {
    db.execute_batch(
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

        PRAGMA user_version = 1;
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
fn migrate_v1_to_v2(db: &Connection) -> Result<()> {
    db.execute_batch(
        r#"
        BEGIN;

        CREATE TABLE imports (
            id         INTEGER PRIMARY KEY,
            started_at TEXT NOT NULL,
            source     TEXT
        );

        ALTER TABLE assets ADD COLUMN import_id INTEGER REFERENCES imports(id);

        CREATE INDEX idx_assets_import ON assets(import_id);

        PRAGMA user_version = 2;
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
fn migrate_v2_to_v3(db: &Connection) -> Result<()> {
    db.execute_batch(
        r#"
        BEGIN;
        ALTER TABLE assets ADD COLUMN roll_origin TEXT;
        CREATE INDEX idx_assets_roll_origin ON assets(roll_origin);
        PRAGMA user_version = 3;
        COMMIT;
        "#,
    )?;
    Ok(())
}

/// v3 -> v4: move the canonical Develop state from `assets` into a
/// Primary version and seed one truthful migration baseline per asset.
fn migrate_v3_to_v4(db: &Connection) -> Result<()> {
    db.execute_batch(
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
        PRAGMA user_version = 4;
        COMMIT;
        PRAGMA foreign_keys = ON;
        "#,
    )?;
    Ok(())
}

/// v4 -> v5: add immutable named Develop snapshots. Existing catalogs
/// intentionally receive none; snapshots are user-created milestones.
fn migrate_v4_to_v5(db: &Connection) -> Result<()> {
    db.execute_batch(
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
        PRAGMA user_version = 5;
        COMMIT;
        "#,
    )?;
    Ok(())
}

/// v5 -> v6: add the per-asset active (selected) Develop version mapping
/// (#276). Purely additive (new table only), so unlike `migrate_v0_to_v1`
/// this needs no rebuild of `develop_versions` — the composite
/// `UNIQUE (asset_id, id)` the FK relies on already exists as of v3->v4.
/// Every existing asset selects its Primary version.
fn migrate_v5_to_v6(db: &Connection) -> Result<()> {
    db.execute_batch(
        r#"
        BEGIN;
        CREATE TABLE asset_active_versions (
            asset_id   INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
            version_id INTEGER NOT NULL UNIQUE,
            FOREIGN KEY (asset_id, version_id) REFERENCES develop_versions(asset_id, id)
        );
        INSERT INTO asset_active_versions (asset_id, version_id)
            SELECT asset_id, id FROM develop_versions WHERE is_primary = 1;
        PRAGMA user_version = 6;
        COMMIT;
        "#,
    )?;
    Ok(())
}

/// v6 -> v7: add `assets.hidden` (issue #231's non-destructive "Remove
/// folder from catalog"). Purely additive — every existing asset defaults
/// to visible (`hidden = 0`).
fn migrate_v6_to_v7(db: &Connection) -> Result<()> {
    db.execute_batch(
        "BEGIN;
     ALTER TABLE assets ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
     PRAGMA user_version = 7;
     COMMIT;",
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "migration_tests.rs"]
mod tests;
