//! Backups, integrity checking and recovery (#97). Covers the online-backup
//! engine, pre-migration/scheduled backup triggers, retention pruning, the
//! quick/deep integrity checks, and the corrupt-aside + restore flow.

mod common;

use common::{build_v0_catalog, build_v1_catalog};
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
        import_id: None,
        roll_origin: None,
    })
    .unwrap();
}

fn build_v3_catalog(path: &std::path::Path) {
    common::load_sql_into(path, include_str!("fixtures/schema_v3.sql"));
}

fn build_v5_catalog(path: &std::path::Path) {
    common::load_sql_into(path, include_str!("fixtures/schema_v5.sql"));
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

/// A copy that pauses between small steps takes at least 16 s here, and made a
/// large catalog hold up the app's launch for a minute (#576).
#[test]
fn backing_up_a_large_catalog_does_not_pause() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let writer = Connection::open(&db).unwrap();
    writer
        .execute_batch(
            "CREATE TABLE filler (b BLOB); INSERT INTO filler VALUES (zeroblob(134217728));",
        )
        .unwrap();

    let started = std::time::Instant::now();
    let info = cat.backup(BackupReason::Manual).unwrap();
    let took = started.elapsed();
    assert!(std::fs::metadata(&info.path).unwrap().len() > 128 << 20);
    assert!(took.as_secs_f32() < 16., "backup took {took:?}");
}

/// Someone else saving to the catalog must neither fail nor starve a backup.
#[test]
fn a_backup_finishes_while_another_connection_keeps_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let cat = Catalog::open(&db).unwrap();
    populate(&cat);
    let writer = Connection::open(&db).unwrap();
    writer
        .busy_timeout(std::time::Duration::from_secs(30))
        .unwrap();
    writer
        .execute_batch(
            "CREATE TABLE filler (b BLOB); INSERT INTO filler VALUES (zeroblob(8388608));",
        )
        .unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let copies: Vec<_> = std::thread::scope(|scope| {
        let stop = &stop;
        let writes = scope.spawn(move || {
            let mut count = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                writer
                    .execute("INSERT INTO filler VALUES (x'00')", [])
                    .unwrap();
                count += 1;
            }
            count
        });
        let copies = (0..5).map(|_| cat.backup(BackupReason::Manual)).collect();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(writes.join().unwrap() > 0);
        copies
    });
    for copy in copies {
        let copy = Catalog::open(copy.unwrap().path).unwrap();
        assert_eq!(copy.count().unwrap(), 1);
        assert!(copy.check_deep().unwrap().is_clean());
    }
}

/// Killing the app during a backup leaves the unfinished copy behind.
#[test]
fn unfinished_backups_are_removed_a_day_later() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("catalog.rpedb");
    let dir = tmp.path().join("backups");
    std::fs::create_dir_all(&dir).unwrap();
    let now = chrono::Local::now().format("%Y%m%d-%H%M%S%.6f");
    let old = "20200101-000000.000000-scheduled";
    let kept = [
        format!("catalog-{now}-manual.partial"),
        format!("other-{old}.partial"),
        format!("catalog-{old}.rpedb"),
        "notes.partial".to_string(),
    ];
    let removed = [
        format!("catalog-{old}.partial"),
        format!("catalog-{old}.partial-journal"),
    ];
    for name in kept.iter().chain(&removed) {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    Catalog::open(&db).unwrap();
    for name in kept {
        assert!(dir.join(&name).exists(), "{name} is kept");
    }
    for name in removed {
        assert!(!dir.join(&name).exists(), "{name} is removed");
    }
}

#[test]
fn in_memory_catalogs_cannot_be_backed_up() {
    let cat = Catalog::open_in_memory().unwrap();
    let err = cat.backup(BackupReason::Manual).unwrap_err();
    assert!(err.to_string().contains("in-memory"));
}

/// Open `build` at `db`, assert the mandatory pre-migration backup ran from
/// `from_version` and preserved that version's schema on disk, and return the
/// live catalog (still open) plus the backup's info for version-specific
/// follow-up asserts.
fn assert_premigration_backup(
    db: &std::path::Path,
    build: fn(&std::path::Path),
    from_version: i32,
) -> (Catalog, rpe_catalog::BackupInfo) {
    build(db);
    let (cat, report) = Catalog::open_with_report(db).unwrap();
    assert_eq!(report.migrated_from, Some(from_version));
    let backup_info = report
        .premigration_backup
        .expect("a premigration backup was taken");
    assert_eq!(backup_info.reason, BackupReason::PreMigration);
    assert_eq!(cat.count().unwrap(), 2);

    // The backup itself is untouched: still at the old schema version.
    let backup_conn = Connection::open(&backup_info.path).unwrap();
    let version: i32 = backup_conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        version, from_version,
        "premigration backup preserves the old schema"
    );

    (cat, backup_info)
}

#[test]
fn opening_a_legacy_catalog_migrates_and_leaves_a_premigration_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("legacy.rpedb");
    let (cat, _backup_info) = assert_premigration_backup(&db, build_v0_catalog, 0);
    drop(cat);

    // Opening also takes a scheduled backup (none existed yet), so both a
    // premigration and a scheduled backup are on disk afterward.
    let backups = list_backups(&db).unwrap();
    assert_eq!(backups.len(), 2);
    assert!(backups
        .iter()
        .any(|b| b.reason == BackupReason::PreMigration));
    assert!(backups.iter().any(|b| b.reason == BackupReason::Scheduled));
}

/// The generalized-backup change (hoisted out of the v0 branch, #77): a v1
/// catalog (not just v0) also gets a mandatory pre-migration backup when it
/// upgrades to the current schema.
#[test]
fn opening_a_v1_catalog_migrates_and_leaves_a_premigration_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("v1.rpedb");
    let (cat, _backup_info) = assert_premigration_backup(&db, build_v1_catalog, 1);
    assert_eq!(
        cat.count_untracked().unwrap(),
        2,
        "pre-existing v1 assets have no import event"
    );
}

#[test]
fn opening_a_v3_catalog_migrates_and_leaves_a_premigration_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("v3.rpedb");
    let (cat, backup) = assert_premigration_backup(&db, build_v3_catalog, 3);
    let primary = cat.primary_version(1).unwrap();
    assert_eq!(cat.develop_history(primary.id).unwrap().len(), 1);
    assert!(backup.path.exists());
}

/// v5->v6 (#276) adds `asset_active_versions`; opening a v5 catalog must take
/// the same mandatory premigration backup as every other hop, and every
/// pre-existing asset must come out selecting Primary.
#[test]
fn opening_a_v5_catalog_migrates_and_leaves_a_premigration_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("v5.rpedb");
    let (cat, backup) = assert_premigration_backup(&db, build_v5_catalog, 5);
    for asset_id in [1, 2] {
        let active = cat.active_develop_version(asset_id).unwrap();
        let primary = cat.primary_version(asset_id).unwrap();
        assert_eq!(
            active, primary,
            "pre-existing asset {asset_id} selects Primary"
        );
    }
    assert!(backup.path.exists());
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

    // Write garbage into the canonical Primary state via a raw connection,
    // bypassing the Catalog API (simulating on-disk corruption).
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_versions SET current_develop_json = 'not json' WHERE asset_id = 1",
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
        .any(|f| f.asset_id == Some(1) && f.message.contains("current JSON")));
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
