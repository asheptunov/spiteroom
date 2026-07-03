//! Schema versioning (v0 → v1, roll files #24). Builds a byte-for-byte legacy
//! v0 catalog with raw SQL — exactly what pre-roll builds created — then opens
//! it through `Catalog` and asserts the migration preserved everything.

use rpe_catalog::Catalog;
use rusqlite::{params, Connection};

/// The original, pre-versioning schema (as shipped before `frame_index`):
/// `path` UNIQUE, no frame column, `PRAGMA user_version` left at 0.
const V0_SCHEMA: &str = r#"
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
const V0_METADATA_JSON: &str = r#"{
    "make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,
    "aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25",
    "orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB",
    "bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],
    "wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null
}"#;

fn build_v0_catalog(path: &std::path::Path) {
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

#[test]
fn v0_catalog_migrates_preserving_assets_and_tags() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("legacy.rpedb");
    build_v0_catalog(&db);

    // Opening runs the migration.
    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.count().unwrap(), 2);

    let a = cat.get(1).unwrap().expect("asset 1 survives migration");
    assert_eq!(a.filename, "a.arw");
    assert_eq!(a.frame_index, 0, "legacy assets are frame 0 of their file");
    assert_eq!(a.cull.rating, 3);
    assert_eq!(a.cull.notes.as_deref(), Some("keeper"));
    assert_eq!(
        a.cull.tags,
        vec!["trip".to_string()],
        "tag links kept (ids preserved)"
    );
    assert_eq!(a.metadata.cpp, 1, "pre-cpp metadata defaults to mosaic");

    // The migrated schema accepts a second frame of an existing path (the
    // whole point of v1) but still rejects a duplicate (path, frame).
    drop(cat);
    let conn = Connection::open(&db).unwrap();
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    let insert_frame = |frame: i64| {
        conn.execute(
            r#"INSERT INTO assets
               (path, frame_index, filename, content_hash, file_size,
                imported_at, metadata_json, develop_json)
               VALUES ('/photos/a.arw', ?1, 'a.arw', 'hash1', 1000,
                       '2026-07-01T00:00:00+00:00', ?2, ?3)"#,
            params![
                frame,
                V0_METADATA_JSON,
                rpe_core::DevelopSettings::default().to_json().unwrap()
            ],
        )
    };
    insert_frame(1).expect("same path, new frame: allowed after migration");
    insert_frame(1).expect_err("duplicate (path, frame): still rejected");
}

#[test]
fn reopening_a_migrated_catalog_is_a_noop() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("legacy.rpedb");
    build_v0_catalog(&db);

    drop(Catalog::open(&db).unwrap()); // migrate
    let cat = Catalog::open(&db).unwrap(); // reopen at v1
    assert_eq!(cat.count().unwrap(), 2);
}

#[test]
fn catalogs_from_a_newer_build_refuse_to_open() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("future.rpedb");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA user_version = 999;").unwrap();
    }
    let err = match Catalog::open(&db) {
        Ok(_) => panic!("a v999 catalog must refuse to open"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("999"), "unexpected error: {err}");
}
