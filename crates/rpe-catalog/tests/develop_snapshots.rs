//! Named Develop snapshot persistence and collision/transaction hazards (#275).

use super::common;

use rpe_catalog::{Catalog, CatalogError, DevelopAction, NewAsset, SnapshotSource};
use rpe_core::{Crop, DevelopSettings, Orientation};
use rusqlite::{params, Connection};

fn new_asset(key: &str, develop: DevelopSettings) -> NewAsset {
    NewAsset {
        path: format!("/photos/{key}.arw").into(),
        filename: format!("{key}.arw"),
        content_hash: format!("hash-{key}"),
        file_size: 1_000,
        captured_at: None,
        metadata: serde_json::from_str(common::V0_METADATA_JSON).unwrap(),
        develop,
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
}

fn insert(cat: &Catalog, key: &str) -> (i64, i64) {
    let asset_id = cat
        .insert_asset(&new_asset(key, DevelopSettings::default()))
        .unwrap();
    let version_id = cat.primary_version(asset_id).unwrap().id;
    (asset_id, version_id)
}

#[test]
fn current_and_history_sources_preserve_complete_json_without_changing_current() {
    let cat = Catalog::open_in_memory().unwrap();
    let (asset_id, version_id) = insert(&cat, "sources");
    let baseline = cat.develop_history(version_id).unwrap()[0].clone();
    let complete = DevelopSettings {
        exposure: 0.75,
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.7,
            height: 0.6,
            angle: 1.25,
        }),
        orientation: Some(Orientation::Rotate90),
        ..Default::default()
    };
    cat.commit_develop(version_id, &complete, DevelopAction::ExternalUpdate)
        .unwrap();

    let current = cat
        .create_snapshot(version_id, SnapshotSource::Current, "Current state")
        .unwrap();
    let history = cat
        .create_snapshot(version_id, SnapshotSource::History(baseline.id), "Original")
        .unwrap();

    assert_eq!(current.develop, complete);
    assert_eq!(current.source_history_id, None);
    assert_eq!(history.develop, baseline.develop);
    assert_eq!(history.source_history_id, Some(baseline.id));
    assert_eq!(cat.primary_version(asset_id).unwrap().develop, complete);
    assert_eq!(cat.develop_history(version_id).unwrap().len(), 2);
}

#[test]
fn names_trim_lowercase_and_choose_lowest_available_suffix() {
    let cat = Catalog::open_in_memory().unwrap();
    let (_, version_id) = insert(&cat, "names");

    let first = cat
        .create_snapshot(version_id, SnapshotSource::Current, "  Warm treatment  ")
        .unwrap();
    let second = cat
        .create_snapshot(version_id, SnapshotSource::Current, "WARM TREATMENT")
        .unwrap();
    let third = cat
        .create_snapshot(version_id, SnapshotSource::Current, "warm treatment (2)")
        .unwrap();
    let fourth = cat
        .create_snapshot(version_id, SnapshotSource::Current, "warm treatment")
        .unwrap();
    let blank = cat
        .create_snapshot(version_id, SnapshotSource::Current, " \u{2003} ")
        .unwrap();
    let blank_collision = cat
        .create_snapshot(version_id, SnapshotSource::Current, "snapshot")
        .unwrap();

    assert_eq!(first.name, "Warm treatment");
    assert_eq!(second.name, "WARM TREATMENT (2)");
    assert_eq!(third.name, "warm treatment (2) (2)");
    assert_eq!(fourth.name, "warm treatment (3)");
    assert_eq!(blank.name, "Snapshot");
    assert_eq!(blank_collision.name, "snapshot (2)");
    assert!(cat
        .develop_snapshots(version_id)
        .unwrap()
        .windows(2)
        .all(|pair| pair[0].id > pair[1].id));
}

#[test]
fn rename_collision_and_self_key_are_deterministic_without_replacing_rows() {
    let cat = Catalog::open_in_memory().unwrap();
    let (_, version_id) = insert(&cat, "rename");
    let first = cat
        .create_snapshot(version_id, SnapshotSource::Current, "Warm")
        .unwrap();
    let second = cat
        .create_snapshot(version_id, SnapshotSource::Current, "Warm (2)")
        .unwrap();

    let unchanged = cat.rename_snapshot(version_id, first.id, " warm ").unwrap();
    assert_eq!(unchanged, first);
    let renamed = cat.rename_snapshot(version_id, second.id, "WARM").unwrap();
    assert_eq!(renamed.name, "WARM (3)");
    assert_eq!(cat.develop_snapshots(version_id).unwrap().len(), 2);
}

#[test]
fn history_source_cannot_cross_versions() {
    let cat = Catalog::open_in_memory().unwrap();
    let (_, first_version) = insert(&cat, "first");
    let (_, second_version) = insert(&cat, "second");
    let history_id = cat.develop_history(first_version).unwrap()[0].id;

    assert!(matches!(
        cat.create_snapshot(second_version, SnapshotSource::History(history_id), "bad"),
        Err(CatalogError::DevelopSnapshotHistoryVersionMismatch { .. })
    ));
    assert!(cat.develop_snapshots(second_version).unwrap().is_empty());
}

#[test]
fn equal_timestamps_order_by_id_and_rename_delete_leave_state_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("snapshots.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "ordering");
    let original = cat.primary_version(asset_id).unwrap().develop;
    let history_len = cat.develop_history(version_id).unwrap().len();
    let first = cat
        .create_snapshot(version_id, SnapshotSource::Current, "one")
        .unwrap();
    let second = cat
        .create_snapshot(version_id, SnapshotSource::Current, "two")
        .unwrap();

    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_snapshots SET created_at = '2026-07-23T12:00:00.000Z' WHERE version_id = ?1",
        params![version_id],
    )
    .unwrap();
    let listed = cat.develop_snapshots(version_id).unwrap();
    assert_eq!(listed[0].id, second.id);
    assert_eq!(listed[1].id, first.id);

    let renamed = cat
        .rename_snapshot(version_id, first.id, "renamed")
        .unwrap();
    assert_eq!(renamed.develop, original);
    cat.delete_snapshot(version_id, second.id).unwrap();
    assert_eq!(cat.primary_version(asset_id).unwrap().develop, original);
    assert_eq!(cat.develop_history(version_id).unwrap().len(), history_len);
}

#[test]
fn restore_appends_one_event_preserves_later_history_and_snapshot() {
    let cat = Catalog::open_in_memory().unwrap();
    let (asset_id, version_id) = insert(&cat, "restore");
    let baseline = cat.develop_history(version_id).unwrap()[0].clone();
    let snapshot = cat
        .create_snapshot(version_id, SnapshotSource::History(baseline.id), "Original")
        .unwrap();
    let later = DevelopSettings {
        exposure: 1.0,
        contrast: 33.0,
        ..Default::default()
    };
    let later_entry = cat
        .commit_develop(version_id, &later, DevelopAction::ExternalUpdate)
        .unwrap()
        .unwrap();
    let history_before = cat.develop_history(version_id).unwrap();

    let restored = cat.restore_snapshot(version_id, snapshot.id).unwrap();
    let history_after = cat.develop_history(version_id).unwrap();
    assert_eq!(history_after.len(), history_before.len() + 1);
    assert_eq!(history_after[0].id, restored.id);
    assert_eq!(restored.action_key, "restore_snapshot");
    assert_eq!(restored.label, "Restored snapshot: Original");
    assert_eq!(restored.develop, baseline.develop);
    assert!(history_after.iter().any(|entry| entry.id == later_entry.id));
    assert_eq!(
        cat.primary_version(asset_id).unwrap().develop,
        baseline.develop
    );
    assert_eq!(cat.develop_snapshots(version_id).unwrap(), vec![snapshot]);
}

#[test]
fn snapshot_insert_failure_rolls_back_and_asset_delete_cascades() {
    let db = tempfile::tempdir().unwrap();
    let path = db.path().join("failure.rpedb");
    let cat = Catalog::open(&path).unwrap();
    let (asset_id, version_id) = insert(&cat, "failure-file");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_snapshot_insert BEFORE INSERT ON develop_snapshots BEGIN SELECT RAISE(ABORT, 'forced snapshot failure'); END;",
    )
    .unwrap();
    assert!(cat
        .create_snapshot(version_id, SnapshotSource::Current, "blocked")
        .is_err());
    assert!(cat.develop_snapshots(version_id).unwrap().is_empty());
    drop(conn);
    cat.remove_asset(asset_id).unwrap();
    assert!(matches!(
        cat.develop_snapshots(version_id),
        Err(CatalogError::DevelopVersionNotFound(_))
    ));
}

#[test]
fn mutations_report_version_not_found_when_the_version_is_gone() {
    let cat = Catalog::open_in_memory().unwrap();
    let (asset_id, version_id) = insert(&cat, "vanished-version");
    let snapshot = cat
        .create_snapshot(version_id, SnapshotSource::Current, "orphaned")
        .unwrap();
    cat.remove_asset(asset_id).unwrap();

    assert!(matches!(
        cat.rename_snapshot(version_id, snapshot.id, "new name"),
        Err(CatalogError::DevelopVersionNotFound(_))
    ));
    assert!(matches!(
        cat.delete_snapshot(version_id, snapshot.id),
        Err(CatalogError::DevelopVersionNotFound(_))
    ));
    assert!(matches!(
        cat.restore_snapshot(version_id, snapshot.id),
        Err(CatalogError::DevelopVersionNotFound(_))
    ));
}

#[test]
fn deep_integrity_reports_invalid_snapshot_json_with_asset_id() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("integrity.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "integrity");
    let snapshot = cat
        .create_snapshot(version_id, SnapshotSource::Current, "broken")
        .unwrap();
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_snapshots SET develop_json = 'broken' WHERE id = ?1",
        params![snapshot.id],
    )
    .unwrap();
    let report = cat.check_deep().unwrap();
    assert!(report.findings.iter().any(|finding| {
        finding.asset_id == Some(asset_id) && finding.message.contains("snapshot")
    }));
}
