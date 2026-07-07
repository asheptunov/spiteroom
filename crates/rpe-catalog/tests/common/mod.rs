//! Shared test fixtures. Not a test binary itself (lives under `tests/common/`
//! rather than directly under `tests/`), included via `mod common;` by the
//! integration tests that need it.

use rusqlite::{params, Connection};

/// The original, pre-versioning schema (as shipped before `frame_index`):
/// `path` UNIQUE, no frame column, `PRAGMA user_version` left at 0.
pub const V0_SCHEMA: &str = r#"
    CREATE TABLE assets (
        id            INTEGER PRIMARY KEY,
        path          TEXT NOT NULL UNIQUE,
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
        missing       INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX idx_assets_hash     ON assets(content_hash);
    CREATE INDEX idx_assets_captured ON assets(captured_at);
    CREATE INDEX idx_assets_rating   ON assets(rating);
    CREATE TABLE tags (
        id   INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE
    );
    CREATE TABLE asset_tags (
        asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
        tag_id   INTEGER NOT NULL REFERENCES tags(id)   ON DELETE CASCADE,
        PRIMARY KEY (asset_id, tag_id)
    );
"#;

/// Minimal-but-valid metadata JSON as a v0 build would have serialized it
/// (notably: no `cpp` field — that default is exercised too).
pub const V0_METADATA_JSON: &str = r#"{
    "make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,
    "aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25",
    "orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB",
    "bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],
    "wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null
}"#;

/// Build a byte-for-byte legacy v0 catalog at `path` — two assets, one tag —
/// exactly what pre-roll builds created.
pub fn build_v0_catalog(path: &std::path::Path) {
    let develop_json = rpe_core::DevelopSettings::default().to_json().unwrap();
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(V0_SCHEMA).unwrap();
    for (id, file, rating) in [(1, "/photos/a.arw", 3), (2, "/photos/b.cr3", 0)] {
        conn.execute(
            r#"INSERT INTO assets
               (id, path, filename, content_hash, file_size, imported_at,
                captured_at, metadata_json, develop_json, rating, notes)
               VALUES (?1, ?2, ?3, ?4, 1000, '2026-06-13T09:00:00+00:00',
                       '2026-06-13T08:05:25', ?5, ?6, ?7, 'keeper')"#,
            params![
                id,
                file,
                file.rsplit('/').next().unwrap(),
                format!("hash{id}"),
                V0_METADATA_JSON,
                develop_json,
                rating
            ],
        )
        .unwrap();
    }
    conn.execute("INSERT INTO tags (id, name) VALUES (1, 'trip')", [])
        .unwrap();
    conn.execute(
        "INSERT INTO asset_tags (asset_id, tag_id) VALUES (1, 1)",
        [],
    )
    .unwrap();
}
