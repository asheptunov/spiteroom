//! Upgrade, rollback and refusal rehearsal (#525): a 0.5.0 catalog (schema 7)
//! moves to the current format, then to format 9 or 10 on the first V2 save.
//! Interruptions inside the upgrade are covered by the crate's
//! `migration_tests`, which can stop it between steps.

use super::common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rpe_catalog::{
    collections, compatibility, list_backups, management, restore_backup, BackupReason, Catalog,
    CatalogError, MAX_READABLE_SCHEMA, SCHEMA_VERSION,
};
use rpe_core::{ProcessVersion, V2Minor};
use rusqlite::{types::Value, Connection, OpenFlags};

type Dump = BTreeMap<String, Vec<Vec<Value>>>;

/// The frozen schema-7 fixture plus the records a real library accumulates:
/// burst frames, a missing and a hidden photo, an edited second version, a
/// snapshot, notes and saved Library state.
fn build_v7(path: &Path) {
    common::load_sql_into(path, include_str!("fixtures/schema_v7.sql"));
    common::load_sql_into(
        path,
        r#"
        PRAGMA journal_mode = WAL;
        INSERT INTO imports VALUES (1, '2026-06-13T09:00:00+00:00', '/photos/card');
        INSERT INTO assets (id, path, frame_index, filename, content_hash, file_size,
            imported_at, metadata_json, rating, flag, label, missing, hidden, import_id)
        SELECT id + 10, '/photos/roll.cr3', id - 1, 'roll.cr3', 'roll', 3000,
            imported_at, metadata_json, 5, 1, 'red', 0, 0, 1 FROM assets;
        INSERT INTO assets (id, path, filename, content_hash, file_size, imported_at,
            metadata_json, missing, hidden)
        SELECT 20, '/photos/gone.arw', 'gone.arw', 'gone', 1, imported_at,
            metadata_json, 1, 1 FROM assets WHERE id = 1;
        INSERT INTO develop_versions
        SELECT id + 10, asset_id + 10, 1, name, name_key, 1, current_develop_json, created_at
            FROM develop_versions;
        INSERT INTO develop_versions
        SELECT 20, 20, 1, name, name_key, 1, current_develop_json, created_at
            FROM develop_versions WHERE id = 1;
        INSERT INTO develop_versions
        SELECT 30, 1, 2, 'Warm', 'warm', 0,
            replace(current_develop_json, '"exposure":0.0', '"exposure":1.25'), created_at
            FROM develop_versions WHERE id = 1;
        INSERT INTO develop_version_sequences VALUES (11, 2), (12, 2), (20, 2);
        UPDATE develop_version_sequences SET next_ordinal = 3 WHERE asset_id = 1;
        INSERT INTO asset_active_versions VALUES (11, 11), (12, 12), (20, 20);
        UPDATE asset_active_versions SET version_id = 30 WHERE asset_id = 1;
        INSERT INTO develop_snapshots
        SELECT 1, 30, 'Before print', 'before print', created_at, current_develop_json, NULL
            FROM develop_versions WHERE id = 30;
        INSERT INTO asset_tags VALUES (11, 1), (20, 1);
        CREATE TABLE gui_library_state (id INTEGER PRIMARY KEY CHECK(id=1), json TEXT NOT NULL);
        INSERT INTO gui_library_state VALUES (1, '{"selection":[1,11]}');
        "#,
    );
}

fn read_only(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

fn version(path: &Path) -> i32 {
    read_only(path)
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

/// Every row of every table.
fn dump(path: &Path) -> Dump {
    let db = read_only(path);
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = stmt.column_count();
            let mut rows: Vec<Vec<Value>> = stmt
                .query_map([], |r| (0..columns).map(|i| r.get(i)).collect())
                .unwrap()
                .map(Result::unwrap)
                .collect();
            rows.sort_by_key(|row| format!("{row:?}"));
            (table, rows)
        })
        .collect()
}

#[track_caller]
fn assert_preserved(before: &Dump, path: &Path) {
    let after = dump(path);
    for (table, rows) in before {
        assert_eq!(after.get(table), Some(rows), "table {table} changed");
    }
}

#[test]
fn a_0_5_catalog_upgrades_reopens_twice_and_keeps_a_usable_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    build_v7(&path);
    let before = dump(&path);

    let (catalog, report) = Catalog::open_with_report(&path).unwrap();
    assert_eq!(report.migrated_from, Some(7));
    let backup = report.premigration_backup.unwrap().path;
    drop(catalog);
    assert_eq!(version(&path), SCHEMA_VERSION);
    assert_preserved(&before, &path);

    for _ in 0..2 {
        let (catalog, report) = management::open_existing(&path).unwrap();
        assert_eq!(report.migrated_from, None);
        assert!(report.premigration_backup.is_none());
        assert!(catalog.check_deep().unwrap().is_clean());
        drop(catalog);
        assert_preserved(&before, &path);
    }

    // Collections are new in this format; adding them leaves the photos alone.
    let catalog = Catalog::open(&path).unwrap();
    let group = collections::create(&catalog, "After the upgrade", &[1, 11, 20]).unwrap();
    drop(catalog);
    let catalog = Catalog::open(&path).unwrap();
    assert_eq!(
        collections::list(&catalog).unwrap().groups[&group].1.len(),
        3
    );
    drop(catalog);
    assert_preserved(&before, &path);

    // The backup is the old format, unchanged, and can be restored elsewhere.
    management::validate(&backup).unwrap();
    assert_eq!(version(&backup), 7);
    assert_eq!(dump(&backup), before);
    let elsewhere = dir.path().join("restored").join("catalog.rpedb");
    std::fs::create_dir(elsewhere.parent().unwrap()).unwrap();
    restore_backup(&elsewhere, &backup).unwrap();
    assert_eq!(version(&elsewhere), 7);
    assert_eq!(dump(&elsewhere), before);
}

#[test]
fn an_unwritable_backup_folder_blocks_the_upgrade_until_it_is_fixed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    build_v7(&path);
    let before = dump(&path);
    // A file where the folder belongs fails the same way on every platform.
    let folder = dir.path().join("backups");
    std::fs::write(&folder, b"not a folder").unwrap();

    for _ in 0..2 {
        assert!(matches!(
            Catalog::open(&path),
            Err(CatalogError::Io(_) | CatalogError::Db(_))
        ));
        assert_eq!(version(&path), 7);
        assert_eq!(dump(&path), before, "nothing migrated without a backup");
    }

    std::fs::remove_file(&folder).unwrap();
    let (_catalog, report) = Catalog::open_with_report(&path).unwrap();
    assert!(report.premigration_backup.unwrap().path.exists());
    assert_preserved(&before, &path);
}

#[test]
fn a_step_that_fails_midway_rolls_back_and_succeeds_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    build_v7(&path);
    // Collides with an index the upgrade creates after its first two tables.
    common::load_sql_into(&path, "CREATE TABLE collection_by_asset(id);");
    let before = dump(&path);

    assert!(Catalog::open(&path).is_err());
    assert_eq!(version(&path), 7);
    assert_eq!(dump(&path), before, "no partial collection tables");

    common::load_sql_into(&path, "DROP TABLE collection_by_asset;");
    drop(Catalog::open(&path).unwrap());
    assert_eq!(version(&path), SCHEMA_VERSION);
}

fn v2_edit(catalog: &Catalog) -> rpe_catalog::Result<()> {
    let mut develop = catalog.get(1)?.unwrap().develop;
    develop.process_version = ProcessVersion::V2;
    develop.exposure = 0.5;
    catalog.update_develop(1, &develop)
}

#[test]
fn the_first_v2_save_needs_a_backup_and_moves_to_format_9_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    build_v7(&path);
    let catalog = Catalog::open(&path).unwrap();
    let before = dump(&path);
    let folder = dir.path().join("backups");
    let saved = dir.path().join("saved-backups");
    std::fs::rename(&folder, &saved).unwrap();
    std::fs::write(&folder, b"not a folder").unwrap();

    assert!(v2_edit(&catalog).is_err());
    assert_eq!(version(&path), SCHEMA_VERSION);
    assert_eq!(dump(&path), before, "old format and old settings");

    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&saved, &folder).unwrap();
    let premigration = || {
        list_backups(&path)
            .unwrap()
            .into_iter()
            .filter(|b| b.reason == BackupReason::PreMigration)
            .collect::<Vec<_>>()
    };
    let upgrade_backup = premigration().remove(0);
    v2_edit(&catalog).unwrap();
    assert_eq!(version(&path), 9);
    let backups = premigration();
    assert_eq!(backups.len(), 2);
    assert_eq!(backups[1], upgrade_backup, "the 0.5.0 backup stays");
    assert_eq!(version(&backups[0].path), SCHEMA_VERSION);
    assert_eq!(dump(&backups[0].path), before);

    v2_edit(&catalog).unwrap();
    assert_eq!(premigration().len(), 2, "one backup per format change");
    drop(catalog);
    let (catalog, report) = management::open_existing(&path).unwrap();
    assert_eq!(report.migrated_from, None);
    assert_eq!(
        catalog.get(1).unwrap().unwrap().develop.process_version,
        ProcessVersion::V2
    );
}

/// 0.6.1 keeps opening a catalog until an edit needs a newer version.
#[test]
fn only_a_v2_2_save_moves_format_9_to_10() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    build_v7(&path);
    let mut catalog = Catalog::open(&path).unwrap();
    v2_edit(&catalog).unwrap();
    let requirement = || {
        Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT schema_version,minimum_version FROM catalog_compatibility",
                [],
                |r| Ok((r.get::<_, i32>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .unwrap()
    };
    let format_9 = (9, Some("0.6.0".to_string()));
    for minor in [V2Minor::V2_1, V2Minor::V2_0] {
        let mut edit = catalog.get(1).unwrap().unwrap().develop;
        edit.v2_minor = minor;
        catalog.update_develop(1, &edit).unwrap();
        drop(catalog);
        catalog = Catalog::open(&path).unwrap();
        assert_eq!((version(&path), requirement()), (9, format_9.clone()));
    }
    // Switching another photo to V2 would raise it, but this one is not new to V2.
    assert!(compatibility::needs_process_upgrade(&catalog).unwrap());
    assert!(compatibility::has_stored_v2(&catalog).unwrap());

    let before = dump(&path);
    let mut edit = catalog.get(1).unwrap().unwrap().develop;
    edit.v2_minor = V2Minor::V2_2;
    catalog.update_develop(1, &edit).unwrap();
    assert_eq!(version(&path), MAX_READABLE_SCHEMA);
    assert!(!compatibility::needs_process_upgrade(&catalog).unwrap());
    let backup = list_backups(&path).unwrap().remove(0);
    assert_eq!(backup.reason, BackupReason::PreMigration);
    assert_eq!(version(&backup.path), 9);
    assert_eq!(dump(&backup.path), before);

    // An older edit afterwards, or opening the catalog again, never lowers it.
    v2_edit(&catalog).unwrap();
    drop(catalog);
    drop(Catalog::open(&path).unwrap());
    assert_eq!(version(&path), MAX_READABLE_SCHEMA);
    assert_eq!(requirement().0, MAX_READABLE_SCHEMA);
}

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| (path.clone(), std::fs::read(path).unwrap()))
        .collect()
}

/// A catalog from a future build, as `catalog.rpedb` in a new folder. With
/// `interrupted`, the newer format exists only in the write-ahead log, as it
/// would after that build stopped without closing the file.
fn future(interrupted: bool) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let writer_dir = dir.path().join("writer");
    std::fs::create_dir(&writer_dir).unwrap();
    let source = writer_dir.join("catalog.rpedb");
    drop(Catalog::open(&source).unwrap());
    let writer = Connection::open(&source).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA user_version=999;")
        .unwrap();
    let target = dir.path().join("reader");
    std::fs::create_dir(&target).unwrap();
    let path = target.join("catalog.rpedb");
    if !interrupted {
        drop(writer);
        std::fs::copy(&source, &path).unwrap();
    } else {
        for suffix in ["", "-wal", "-shm"] {
            let name = format!("catalog.rpedb{suffix}");
            // Windows locks parts of the live -shm; the log alone is enough.
            if let Ok(bytes) = std::fs::read(writer_dir.join(&name)) {
                std::fs::write(target.join(name), bytes).unwrap();
            }
        }
        assert!(target.join("catalog.rpedb-wal").exists());
    }
    (dir, path)
}

#[test]
fn a_future_format_is_refused_without_changing_any_file() {
    for interrupted in [false, true] {
        type Open = fn(&Path) -> bool;
        let attempts: [(&str, Open); 3] = [
            ("open", |p| {
                matches!(Catalog::open(p), Err(CatalogError::SchemaTooNew(999, _)))
            }),
            ("open_existing", |p| {
                matches!(
                    management::open_existing(p),
                    Err(CatalogError::SchemaTooNew(999, _))
                )
            }),
            ("validate", |p| {
                matches!(
                    management::validate(p),
                    Err(CatalogError::SchemaTooNew(999, _))
                )
            }),
        ];
        for (name, refused) in attempts {
            let (_dir, path) = future(interrupted);
            let folder = path.parent().unwrap();
            let mut before = files(folder);
            assert!(refused(&path), "{name}, interrupted={interrupted}");
            let mut after = files(folder);
            // -shm is SQLite's rebuildable index of the log, not catalog data.
            let shm = folder.join("catalog.rpedb-shm");
            before.remove(&shm);
            after.remove(&shm);
            assert_eq!(
                before.keys().collect::<Vec<_>>(),
                after.keys().collect::<Vec<_>>(),
                "{name}, interrupted={interrupted}"
            );
            assert!(
                before == after,
                "{name}, interrupted={interrupted}: bytes changed"
            );
            assert!(!folder.join("backups").exists());
        }
    }
}
