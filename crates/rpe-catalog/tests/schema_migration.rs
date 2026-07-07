//! Schema versioning (v0 → v1, roll files #24). Builds a byte-for-byte legacy
//! v0 catalog with raw SQL — exactly what pre-roll builds created — then opens
//! it through `Catalog` and asserts the migration preserved everything.

mod common;

use common::{build_v0_catalog, V0_METADATA_JSON};
use rpe_catalog::Catalog;
use rusqlite::{params, Connection};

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
