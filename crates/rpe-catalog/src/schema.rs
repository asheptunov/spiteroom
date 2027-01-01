//! The tables of a new catalog.

use rusqlite::Connection;

use crate::error::Result;

/// Creates format 7's tables and stamps them in one transaction. The upgrade
/// adds the rest.
pub(crate) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        r#"
        BEGIN;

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

        PRAGMA user_version = 7;
        COMMIT;
        "#,
    )?;
    Ok(())
}

/// Indexes the links that SQLite follows backwards when a row is deleted.
///
/// Without them it reads the whole table once per deleted History step: removing
/// 200 photos from a catalog with 50,000 steps took 108 seconds (#529). Runs at
/// every open, so catalogs already in the current format get them too.
pub(crate) fn index_links(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_develop_history_source
             ON develop_history(source_history_id);
         CREATE INDEX IF NOT EXISTS idx_develop_snapshots_source
             ON develop_snapshots(source_history_id);
         CREATE INDEX IF NOT EXISTS idx_asset_tags_tag ON asset_tags(tag_id);
         CREATE INDEX IF NOT EXISTS idx_assets_folded_filename ON assets(lower(filename));",
    )?;
    Ok(())
}
