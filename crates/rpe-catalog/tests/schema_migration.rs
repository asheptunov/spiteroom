//! Schema versioning regression corpus (#97, roll files #24). One
//! `tests/fixtures/schema_vN.sql` file per historical schema version — frozen,
//! reviewable SQL, not a binary `.rpedb` — each carrying the same two assets
//! and one tag exactly as that version stored them. The corpus test discovers
//! every `schema_v*.sql` fixture from the directory itself and opens it
//! through `Catalog`, asserting the same invariants regardless of starting
//! version, so "regression test against older versions" grows by just
//! dropping in a new fixture file — no separate list to remember to update.
//! See docs/CATALOG-COMPAT.md for the process to follow when adding one.

use super::common;

use std::path::PathBuf;

use common::V0_METADATA_JSON;
use rpe_catalog::{Catalog, SCHEMA_VERSION};
use rusqlite::{params, Connection};

pub(super) fn fixtures_dir() -> PathBuf {
    if cfg!(all(target_os = "ios", target_abi = "sim")) {
        return rpe_core::test_support::samples_dir().with_file_name("fixtures");
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Every frozen fixture under `tests/fixtures/`, discovered from the
/// directory itself rather than a hand-maintained list — so a fixture added
/// per the `docs/CATALOG-COMPAT.md` checklist is automatically exercised
/// instead of silently skipped if a contributor forgets to register it.
fn discover_fixtures() -> Vec<String> {
    let dir = fixtures_dir();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("schema_v") && name.ends_with(".sql"))
        .collect();
    names.sort();
    names
}

/// Build a temp catalog file from a fixture's SQL. Returns the `TempDir`
/// guard alongside the path so the caller controls its lifetime.
fn build_fixture_db(name: &str) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("fixture.rpedb");
    let sql_path = fixtures_dir().join(name);
    let sql = std::fs::read_to_string(&sql_path)
        .unwrap_or_else(|e| panic!("reading fixture {name}: {e}"));
    common::load_sql_into(&db, &sql);
    (tmp, db)
}

/// Invariants every fixture must satisfy after opening, regardless of which
/// historical version it started at.
fn assert_invariants(cat: &Catalog, fixture: &str) {
    assert_eq!(cat.count().unwrap(), 2, "{fixture}: asset count");

    let a = cat
        .get(1)
        .unwrap()
        .unwrap_or_else(|| panic!("{fixture}: asset 1 missing"));
    assert_eq!(a.filename, "a.arw", "{fixture}");
    assert_eq!(a.frame_index, 0, "{fixture}: pre-roll assets are frame 0");
    assert_eq!(a.cull.rating, 3, "{fixture}");
    assert_eq!(a.cull.notes.as_deref(), Some("keeper"), "{fixture}");
    assert_eq!(
        a.cull.tags,
        vec!["trip".to_string()],
        "{fixture}: tag links kept (ids preserved)"
    );
    assert_eq!(
        a.metadata.cpp, 1,
        "{fixture}: pre-cpp metadata defaults to mosaic"
    );
    assert_eq!(
        a.import_id, None,
        "{fixture}: pre-tracking assets land in the untracked fallback"
    );
    let expected_exposure = if fixture == "schema_v3.sql" {
        0.75
    } else {
        0.0
    };
    assert_eq!(
        a.develop.exposure, expected_exposure,
        "{fixture}: current edited appearance preserved"
    );

    let b = cat
        .get(2)
        .unwrap()
        .unwrap_or_else(|| panic!("{fixture}: asset 2 missing"));
    assert_eq!(b.filename, "b.cr3", "{fixture}");
    assert_eq!(b.cull.rating, 0, "{fixture}");
    assert!(b.cull.tags.is_empty(), "{fixture}");
    assert_eq!(b.import_id, None, "{fixture}: untracked fallback");

    for asset in [&a, &b] {
        let primary = cat.primary_version(asset.id).unwrap();
        assert_eq!(primary.asset_id, asset.id, "{fixture}: version owner");
        assert_eq!(primary.name, "Primary", "{fixture}: Primary name");
        assert!(primary.is_primary, "{fixture}: Primary marker");
        assert_eq!(
            primary.develop, asset.develop,
            "{fixture}: current Develop state"
        );
        let history = cat.develop_history(primary.id).unwrap();
        assert_eq!(history.len(), 1, "{fixture}: one truthful baseline");
        assert_eq!(history[0].action_key, "history_enabled", "{fixture}");
        assert_eq!(
            history[0].label, "State before History was enabled",
            "{fixture}"
        );
        assert_eq!(history[0].develop, asset.develop, "{fixture}");
        assert_eq!(history[0].source_history_id, None, "{fixture}");
        assert!(
            cat.develop_snapshots(primary.id).unwrap().is_empty(),
            "{fixture}: historical versions receive no snapshots"
        );
    }

    let conn = Connection::open(cat.path().expect("fixture is file-backed")).unwrap();
    let sequences: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM develop_version_sequences WHERE next_ordinal = 2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sequences, 2, "{fixture}: sequence initialized to 2");
}

#[test]
fn all_historical_fixtures_upgrade_to_current_schema_intact() {
    let fixtures = discover_fixtures();
    assert!(!fixtures.is_empty(), "no schema_v*.sql fixtures found");

    for fixture in &fixtures {
        let (_tmp, db) = build_fixture_db(fixture);

        // First open: migrates (if needed) and lands on the current version.
        let cat = Catalog::open(&db).unwrap_or_else(|e| panic!("opening {fixture} failed: {e}"));
        assert_invariants(&cat, fixture);
        drop(cat);

        let version: i32 = Connection::open(&db)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            version, SCHEMA_VERSION,
            "{fixture} did not land on the current schema version"
        );

        // Second open: must be a no-op (no re-migration, no data loss).
        let cat = Catalog::open(&db).unwrap_or_else(|e| panic!("reopening {fixture}: {e}"));
        assert_invariants(&cat, fixture);
    }
}

/// v1-specific behavior (not a cross-version invariant): the whole point of
/// the v0→v1 migration is that a second frame of an existing path becomes
/// legal, while a true duplicate (path, frame) still isn't.
#[test]
fn after_migrating_from_v0_the_schema_accepts_a_second_frame_of_the_same_path() {
    let (_tmp, db) = build_fixture_db("schema_v0.sql");
    drop(Catalog::open(&db).unwrap()); // migrate

    let conn = Connection::open(&db).unwrap();
    let insert_frame = |frame: i64| {
        conn.execute(
            r#"INSERT INTO assets
               (path, frame_index, filename, content_hash, file_size,
                 imported_at, metadata_json)
               VALUES ('/photos/a.arw', ?1, 'a.arw', 'hash1', 1000,
                       '2026-07-01T00:00:00+00:00', ?2)"#,
            params![frame, V0_METADATA_JSON],
        )
    };
    insert_frame(1).expect("same path, new frame: allowed after migration");
    insert_frame(1).expect_err("duplicate (path, frame): still rejected");
}

/// v2-specific behavior: after migrating from v1, `assets.import_id` is a
/// real FK to `imports(id)` — enforced because `foreign_keys = ON` runs on
/// every open (`check_quick`'s `foreign_key_check`). A valid reference
/// succeeds; a dangling one is rejected.
#[test]
fn after_migrating_from_v1_import_id_is_a_real_foreign_key() {
    let (_tmp, db) = build_fixture_db("schema_v1.sql");
    let cat = Catalog::open(&db).unwrap(); // migrate v1 -> v2

    let import_id = cat.begin_import(None).unwrap();
    let metadata: rpe_core::ImageMetadata = serde_json::from_str(V0_METADATA_JSON).unwrap();
    let ok = cat.insert_asset(&rpe_catalog::NewAsset {
        path: "/photos/c.arw".into(),
        filename: "c.arw".to_string(),
        content_hash: "hash3".to_string(),
        file_size: 1000,
        captured_at: None,
        metadata: metadata.clone(),
        develop: rpe_core::DevelopSettings::default(),
        frame_index: 0,
        import_id: Some(import_id),
        roll_origin: None,
    });
    assert!(ok.is_ok(), "a valid import_id is accepted: {ok:?}");
    drop(cat);

    // A dangling import_id (no such row in `imports`) is rejected immediately
    // — `foreign_keys = ON` makes SQLite check on the insert itself, not just
    // at the next `foreign_key_check`.
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    let err = conn.execute(
        r#"INSERT INTO assets
           (path, frame_index, filename, content_hash, file_size,
             imported_at, metadata_json, import_id)
           VALUES ('/photos/d.arw', 0, 'd.arw', 'hash4', 1000,
                    '2026-07-01T00:00:00+00:00', ?1, 999999)"#,
        params![V0_METADATA_JSON],
    );
    assert!(
        err.is_err(),
        "a dangling import_id must be rejected by the foreign key"
    );
}

/// v3-specific behavior: migrating from an older schema adds the nullable
/// `roll_origin` column; pre-existing rows read back as NULL ("not an extracted
/// frame"), and the extracted-frame duplicate lookup works against it.
#[test]
fn after_migrating_roll_origin_is_null_and_drives_dedup() {
    let (_tmp, db) = build_fixture_db("schema_v1.sql");
    let cat = Catalog::open(&db).unwrap(); // migrate v1 -> v3

    // Every pre-existing (non-extracted) asset has a NULL roll_origin.
    {
        let conn = Connection::open(&db).unwrap();
        let nulls: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE roll_origin IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(nulls, total, "migrated rows carry no roll_origin");
    }

    // An extracted frame's provenance is stored and found by it.
    let metadata: rpe_core::ImageMetadata = serde_json::from_str(V0_METADATA_JSON).unwrap();
    let origin = "containerhash:2".to_string();
    assert!(cat.find_by_roll_origin(&origin).unwrap().is_none());
    cat.insert_asset(&rpe_catalog::NewAsset {
        path: "/lib/IMG_002.dng".into(),
        filename: "IMG_002.dng".to_string(),
        content_hash: "dnghash".to_string(),
        file_size: 1000,
        captured_at: None,
        metadata,
        develop: rpe_core::DevelopSettings::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: Some(origin.clone()),
    })
    .unwrap();
    assert!(
        cat.find_by_roll_origin(&origin).unwrap().is_some(),
        "an extracted frame is found by its container provenance"
    );
}

/// v7-specific behavior (#231): migrating from v6 gives every pre-existing
/// asset `hidden = 0` (visible), and the new hide/unhide API round-trips.
#[test]
fn after_migrating_from_v6_assets_default_visible_and_hide_unhide_round_trips() {
    let (_tmp, db) = build_fixture_db("schema_v6.sql");
    let cat = Catalog::open(&db).unwrap(); // migrate v6 -> v7

    let a = cat.get(1).unwrap().unwrap();
    let b = cat.get(2).unwrap().unwrap();
    assert!(
        !a.hidden && !b.hidden,
        "pre-existing assets default visible"
    );
    assert_eq!(cat.all_assets().unwrap().len(), 2);
    assert!(cat.hidden_assets().unwrap().is_empty());

    assert_eq!(cat.hide_assets(&[a.id]).unwrap(), 1);
    assert!(cat.get(a.id).unwrap().unwrap().hidden);
    assert_eq!(
        cat.all_assets().unwrap().len(),
        1,
        "hidden asset excluded from the library listing"
    );
    assert_eq!(cat.hidden_assets().unwrap().len(), 1);

    // Hiding an already-hidden asset changes nothing further.
    assert_eq!(cat.hide_assets(&[a.id]).unwrap(), 0);

    assert_eq!(cat.unhide_assets(&[a.id]).unwrap(), 1);
    assert!(!cat.get(a.id).unwrap().unwrap().hidden);
    assert_eq!(cat.all_assets().unwrap().len(), 2);
    assert!(cat.hidden_assets().unwrap().is_empty());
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
