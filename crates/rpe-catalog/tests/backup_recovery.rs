//! Backups, integrity checking and recovery (#97). Covers the online-backup
//! engine, pre-migration/scheduled backup triggers, retention pruning, the
//! quick/deep integrity checks, and the corrupt-aside + restore flow.

mod common;

use common::build_v0_catalog;
use rpe_catalog::{list_backups, prune_backups, restore_backup, BackupReason, Catalog};
use rusqlite::Connection;

fn populate(cat: &Catalog) {
    use rpe_core::{DevelopSettings, ImageMetadata};
    let metadata: ImageMetadata = serde_json::from_str(common::V0_METADATA_JSON).unwrap();
    cat.insert_asset(&rpe_catalog::NewAsset {
        path: "/photos/a.arw".into(),
        filename: "a.arw".to_string(),
        content_hash: "hash-a".to_string(),
        file_size: 1000,
        captured_at: Some("2026-06-13T08:05:25".to_string()),
        metadata,
        develop: DevelopSettings::default(),
        frame_index: 0,
    })
    .unwrap();
}

#[test]
fn backup_of_a_populated_catalog_opens_with_the_same_count() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let cat = Catalog::open(&db).unwrap();
    populate(&cat);

    let info = cat.backup(BackupReason::Manual).unwrap();
    assert!(info.path.exists());
    assert_eq!(info.reason, BackupReason::Manual);

    let restored = Catalog::open(&info.path).unwrap();
    assert_eq!(restored.count().unwrap(), 1);
}

#[test]
fn in_memory_catalogs_cannot_be_backed_up() {
    let cat = Catalog::open_in_memory().unwrap();
    let err = cat.backup(BackupReason::Manual).unwrap_err();
    assert!(err.to_string().contains("in-memory"));
}

#[test]
fn opening_a_legacy_catalog_migrates_and_leaves_a_premigration_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("legacy.rpedb");
    build_v0_catalog(&db);

    let (cat, report) = Catalog::open_with_report(&db).unwrap();
    assert_eq!(report.migrated_from, Some(0));
    let backup_info = report
        .premigration_backup
        .expect("a premigration backup was taken");
    assert_eq!(backup_info.reason, BackupReason::PreMigration);
    assert_eq!(cat.count().unwrap(), 2);
    drop(cat);

    // The backup itself is untouched v0 data: still at user_version 0.
    let backup_conn = Connection::open(&backup_info.path).unwrap();
    let version: i32 = backup_conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 0, "premigration backup preserves the old schema");

    // Opening also takes a scheduled backup (none existed yet), so both a
    // premigration and a scheduled backup are on disk afterward.
    let backups = list_backups(&db).unwrap();
    assert_eq!(backups.len(), 2);
    assert!(backups
        .iter()
        .any(|b| b.reason == BackupReason::PreMigration));
    assert!(backups.iter().any(|b| b.reason == BackupReason::Scheduled));
}

#[test]
fn reopening_twice_in_a_row_takes_exactly_one_scheduled_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    drop(Catalog::open(&db).unwrap());
    drop(Catalog::open(&db).unwrap());

    let scheduled: Vec<_> = list_backups(&db)
        .unwrap()
        .into_iter()
        .filter(|b| b.reason == BackupReason::Scheduled)
        .collect();
    assert_eq!(
        scheduled.len(),
        1,
        "second open should see the first scheduled backup as fresh and skip"
    );
}

#[test]
fn retention_pruning_keeps_newest_ten_and_never_prunes_premigration() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");

    // list_backups/prune_backups only parse filenames, so backups can be
    // crafted directly instead of running 15 real online backups — faster
    // and avoids relying on wall-clock sleeps for distinct timestamps.
    let backups_dir = tmp.path().join("backups");
    std::fs::create_dir_all(&backups_dir).unwrap();
    std::fs::write(
        backups_dir.join("catalog-20200101-000000-premigration.rpedb"),
        b"x",
    )
    .unwrap();
    for i in 0..15u32 {
        let name = format!("catalog-202006{:02}-000000-manual.rpedb", i + 1);
        std::fs::write(backups_dir.join(name), b"x").unwrap();
    }

    let removed = prune_backups(&db).unwrap();
    assert_eq!(removed.len(), 5, "15 manual - keep 10 = 5 removed");
    assert!(removed.iter().all(|b| b.reason == BackupReason::Manual));

    let remaining = list_backups(&db).unwrap();
    let manual_remaining = remaining
        .iter()
        .filter(|b| b.reason == BackupReason::Manual)
        .count();
    assert_eq!(manual_remaining, 10);
    assert!(
        remaining
            .iter()
            .any(|b| b.reason == BackupReason::PreMigration),
        "premigration backup is never auto-pruned"
    );
}

#[test]
fn tied_timestamps_sort_the_same_way_every_time() {
    // Two backups that would land on the exact same microsecond (e.g. a
    // scheduled-at-open backup immediately followed by a manual one) must
    // still order deterministically — "newest first" can't depend on
    // `read_dir`'s platform-dependent enumeration order, or `restore`
    // picking the newest backup would be non-reproducible.
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let backups_dir = tmp.path().join("backups");
    std::fs::create_dir_all(&backups_dir).unwrap();
    let tied = "20260707-153012.482000";
    std::fs::write(
        backups_dir.join(format!("catalog-{tied}-scheduled.rpedb")),
        b"x",
    )
    .unwrap();
    std::fs::write(
        backups_dir.join(format!("catalog-{tied}-manual.rpedb")),
        b"x",
    )
    .unwrap();

    let first = list_backups(&db).unwrap();
    let second = list_backups(&db).unwrap();
    assert_eq!(
        first, second,
        "listing the same tied backups twice must produce the same order"
    );
    assert_eq!(
        first[0].reason,
        BackupReason::Manual,
        "on a tie, ordering falls back to path (\"manual\" < \"scheduled\")"
    );
}

#[test]
fn quick_check_passes_on_a_healthy_catalog() {
    let cat = Catalog::open_in_memory().unwrap();
    populate(&cat);
    let report = cat.check_quick().unwrap();
    assert!(report.is_clean(), "findings: {:?}", report.findings);
}

#[test]
fn deep_check_flags_corrupted_develop_json_with_its_asset_id() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let cat = Catalog::open(&db).unwrap();
    populate(&cat);
    drop(cat);

    // Write garbage into develop_json via a raw connection, bypassing the
    // Catalog API (simulating on-disk corruption).
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE assets SET develop_json = 'not json' WHERE id = 1",
        [],
    )
    .unwrap();
    drop(raw);

    let cat = Catalog::open(&db).unwrap();
    let report = cat.check_deep().unwrap();
    assert!(!report.is_clean());
    assert!(report
        .findings
        .iter()
        .any(|f| f.asset_id == Some(1) && f.message.contains("develop_json")));
}

#[test]
fn corrupt_catalog_file_fails_to_open_cleanly_and_restore_recovers_it() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let cat = Catalog::open(&db).unwrap();
    populate(&cat);
    let backup_info = cat.backup(BackupReason::Manual).unwrap();
    drop(cat); // Windows: must close every Connection before touching the file.

    // Clobber the main file and drop any WAL sidecars, so there's no way to
    // reconstruct valid data from them (the main file alone isn't guaranteed
    // to hold committed data in WAL mode otherwise).
    std::fs::write(&db, vec![0xffu8; 4096]).unwrap();
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = db.as_os_str().to_os_string();
        sidecar.push(suffix);
        let _ = std::fs::remove_file(sidecar);
    }

    let open_err = Catalog::open(&db);
    assert!(
        open_err.is_err(),
        "a corrupted catalog must not silently open"
    );

    let aside = restore_backup(&db, &backup_info.path).unwrap();
    assert!(
        aside.exists(),
        "corrupt original was moved aside, not deleted"
    );
    assert!(aside.to_string_lossy().contains(".corrupt-"));

    let restored = Catalog::open(&db).unwrap();
    assert_eq!(restored.count().unwrap(), 1);
    assert!(restored.check_quick().unwrap().is_clean());
}
