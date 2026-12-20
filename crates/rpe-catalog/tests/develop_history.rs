//! Durable per-version Develop History integration and hazard coverage (#160).

mod common;

use std::time::Instant;

use rpe_catalog::{Catalog, CatalogError, DevelopAction, NewAsset};
use rpe_core::{Crop, DevelopSettings, LocalAdjustments, Mask, MaskGeometry, Orientation};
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
fn legacy_process_survives_history_restore_copy_and_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("legacy.rpedb");
    common::build_v0_catalog(&db);
    let cat = Catalog::open(&db).unwrap();
    let primary = cat.primary_version(1).unwrap();
    assert_eq!(
        primary.develop.process_version,
        rpe_core::ProcessVersion::V1
    );
    let initial = cat.develop_history(primary.id).unwrap()[0].id;
    // Serializing an explicit process for the first time is not an edit.
    assert!(cat
        .commit_develop(primary.id, &primary.develop, DevelopAction::Auto)
        .unwrap()
        .is_none());
    let mut edited = primary.develop.clone();
    edited.shadows = 64.0;
    cat.commit_develop(primary.id, &edited, DevelopAction::Auto)
        .unwrap();
    let copy = cat.create_develop_version(1).unwrap();
    cat.restore_history(primary.id, initial).unwrap();
    drop(cat);

    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(1).unwrap().develop, primary.develop);
    assert_eq!(cat.active_develop_version(1).unwrap().develop, edited);
    assert_eq!(cat.develop_history(copy.id).unwrap()[0].develop, edited);
}

#[test]
fn unknown_process_cannot_be_overwritten_or_copied() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("future.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "future");
    let initial = cat.develop_history(version_id).unwrap()[0].id;
    let snapshot = cat
        .create_snapshot(version_id, rpe_catalog::SnapshotSource::Current, "original")
        .unwrap();
    let raw = Connection::open(&db).unwrap();
    let mut future = serde_json::to_value(DevelopSettings::default()).unwrap();
    future["process_version"] = serde_json::json!("v999");
    let future = future.to_string();
    raw.execute(
        "UPDATE develop_versions SET current_develop_json = ?1",
        [&future],
    )
    .unwrap();

    assert!(cat.get(asset_id).is_err());
    assert!(cat.create_develop_version(asset_id).is_err());
    assert!(cat.restore_history(version_id, initial).is_err());
    assert!(cat.restore_snapshot(version_id, snapshot.id).is_err());
    assert!(cat
        .commit_develop(version_id, &DevelopSettings::default(), DevelopAction::Auto)
        .is_err());
    let saved: String = raw
        .query_row(
            "SELECT current_develop_json FROM develop_versions",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, future);
    assert_eq!(cat.develop_history(version_id).unwrap().len(), 1);
}

#[test]
fn fresh_insert_atomically_creates_primary_sequence_and_imported_baseline() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("fresh.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "fresh");

    let primary = cat.primary_version(asset_id).unwrap();
    assert_eq!(primary.id, version_id);
    assert_eq!(primary.name, "Primary");
    assert!(primary.is_primary);
    assert_eq!(primary.develop, DevelopSettings::default());

    let history = cat.develop_history(version_id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].action_key, "import");
    assert_eq!(history[0].label, "Imported");
    assert!(history[0].created_at.ends_with('Z'));
    let fractional = history[0]
        .created_at
        .split('.')
        .nth(1)
        .and_then(|part| part.strip_suffix('Z'))
        .unwrap();
    assert_eq!(fractional.len(), 3, "timestamp has millisecond precision");

    let raw = Connection::open(&db).unwrap();
    let next: i64 = raw
        .query_row(
            "SELECT next_ordinal FROM develop_version_sequences WHERE asset_id = ?1",
            params![asset_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(next, 2);
    let mut columns = raw.prepare("PRAGMA table_info(assets)").unwrap();
    let columns: Vec<String> = columns
        .query_map([], |row| row.get(1))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(!columns.iter().any(|name| name == "develop_json"));
}

#[test]
fn failed_fresh_insert_rolls_back_asset_and_all_develop_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("fresh-failure.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        r#"CREATE TRIGGER fail_version_insert
           BEFORE INSERT ON develop_versions
           BEGIN SELECT RAISE(ABORT, 'forced version failure'); END;"#,
    )
    .unwrap();

    assert!(cat
        .insert_asset(&new_asset("broken", DevelopSettings::default()))
        .is_err());
    assert_eq!(cat.count().unwrap(), 0);
    for table in [
        "develop_versions",
        "develop_version_sequences",
        "develop_history",
    ] {
        let count: i64 = raw
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table} rolled back");
    }
}

#[test]
fn equal_timestamps_still_order_by_descending_id_and_identical_commits_noop() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("order.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (_, version_id) = insert(&cat, "order");

    let mut settings = DevelopSettings {
        exposure: 0.65,
        ..Default::default()
    };
    let first = cat
        .commit_develop(version_id, &settings, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(first.action_key, "exposure");
    assert_eq!(first.label, "Exposure +0.65");
    assert!(cat
        .commit_develop(version_id, &settings, DevelopAction::Auto)
        .unwrap()
        .is_none());

    settings.contrast = 20.0;
    let second = cat
        .commit_develop(version_id, &settings, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(second.action_key, "contrast");
    assert_eq!(second.label, "Contrast +20");

    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_history SET created_at = '2026-07-23T12:00:00.000Z' WHERE version_id = ?1",
        params![version_id],
    )
    .unwrap();
    let history = cat.develop_history(version_id).unwrap();
    assert_eq!(history.len(), 3, "baseline plus two changes");
    assert_eq!(history[0].id, second.id);
    assert_eq!(history[1].id, first.id);
    assert!(history.windows(2).all(|pair| pair[0].id > pair[1].id));
}

#[test]
fn commit_failure_rolls_back_history_and_current_together() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("commit-failure.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "commit-failure");
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        r#"CREATE TRIGGER fail_current_update
           BEFORE UPDATE OF current_develop_json ON develop_versions
           BEGIN SELECT RAISE(ABORT, 'forced current failure'); END;"#,
    )
    .unwrap();

    let changed = DevelopSettings {
        exposure: 1.0,
        ..Default::default()
    };
    assert!(cat
        .commit_develop(version_id, &changed, DevelopAction::Auto)
        .is_err());
    assert_eq!(cat.develop_history(version_id).unwrap().len(), 1);
    assert_eq!(
        cat.primary_version(asset_id).unwrap().develop,
        DevelopSettings::default()
    );
}

#[test]
fn restore_appends_repeated_distinct_events_and_restores_complete_state() {
    let cat = Catalog::open_in_memory().unwrap();
    let (asset_id, version_id) = insert(&cat, "restore");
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
        masks: vec![Mask::from_geometry(MaskGeometry::Linear {
            start: [0.1, 0.2],
            end: [0.8, 0.9],
        })],
        ..Default::default()
    };
    cat.commit_develop(version_id, &complete, DevelopAction::ExternalUpdate)
        .unwrap();
    let later = DevelopSettings {
        contrast: 33.0,
        ..complete.clone()
    };
    let later_entry = cat
        .commit_develop(version_id, &later, DevelopAction::Auto)
        .unwrap()
        .unwrap();

    let restored_once = cat.restore_history(version_id, baseline.id).unwrap();
    let restored_twice = cat.restore_history(version_id, baseline.id).unwrap();
    assert!(restored_twice.id > restored_once.id);
    assert_eq!(restored_once.source_history_id, Some(baseline.id));
    assert_eq!(restored_twice.source_history_id, Some(baseline.id));
    assert_eq!(restored_once.label, "Restored: Imported");
    assert_eq!(
        cat.primary_version(asset_id).unwrap().develop,
        baseline.develop
    );

    let history = cat.develop_history(version_id).unwrap();
    assert_eq!(history.len(), 5);
    assert!(history.iter().any(|entry| entry.id == later_entry.id));
    assert_eq!(history[0].id, restored_twice.id);
    assert_eq!(history[1].id, restored_once.id);
}

#[test]
fn cross_version_restore_is_rejected() {
    let cat = Catalog::open_in_memory().unwrap();
    let (_, first_version) = insert(&cat, "first");
    let (_, second_version) = insert(&cat, "second");
    let source = cat.develop_history(first_version).unwrap()[0].id;
    assert!(matches!(
        cat.restore_history(second_version, source),
        Err(CatalogError::DevelopHistoryVersionMismatch { .. })
    ));
    assert_eq!(cat.develop_history(second_version).unwrap().len(), 1);
}

#[test]
fn second_primary_is_rejected_and_asset_removal_cascades_everything() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("constraints.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, _) = insert(&cat, "constraints");
    let raw = Connection::open(&db).unwrap();
    let json = DevelopSettings::default().to_json().unwrap();
    assert!(raw
        .execute(
            r#"INSERT INTO develop_versions
               (asset_id, ordinal, name, name_key, is_primary,
                current_develop_json, created_at)
               VALUES (?1, 2, 'Another', 'another', 1, ?2,
                       '2026-07-23T12:00:00.000Z')"#,
            params![asset_id, json],
        )
        .is_err());

    cat.remove_asset(asset_id).unwrap();
    for table in [
        "assets",
        "develop_versions",
        "develop_version_sequences",
        "develop_history",
    ] {
        let count: i64 = raw
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table} cascaded");
    }
}

#[test]
fn deep_integrity_reports_invalid_history_json_with_asset_id() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("integrity.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "integrity");
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_history SET develop_json = 'broken' WHERE version_id = ?1",
        params![version_id],
    )
    .unwrap();
    let report = cat.check_deep().unwrap();
    assert!(report.findings.iter().any(|finding| {
        finding.asset_id == Some(asset_id) && finding.message.contains("History")
    }));
}

#[test]
fn large_mask_snapshot_round_trips_and_reports_storage_cost() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("large-mask.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (_, version_id) = insert(&cat, "large-mask");

    let mut seed = 0x1234_5678_u32;
    let coverage: Vec<f32> = (0..512 * 512)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 24) as f32) / 255.0
        })
        .collect();
    let mut mask = Mask::from_geometry(MaskGeometry::raster_from_coverage(512, 512, &coverage));
    mask.adjustments = LocalAdjustments {
        exposure: 0.5,
        ..Default::default()
    };
    let settings = DevelopSettings {
        masks: vec![mask],
        ..Default::default()
    };
    let started = Instant::now();
    cat.commit_develop(version_id, &settings, DevelopAction::Mask)
        .unwrap();
    let elapsed = started.elapsed();
    drop(cat);

    let bytes = std::fs::metadata(&db).unwrap().len();
    eprintln!("large mask History snapshot: {bytes} bytes, commit {elapsed:?}");
    let reopened = Catalog::open(&db).unwrap();
    // Reading back goes through `DevelopSettings::from_json`, which back-fills
    // each component's anchor to the settings' own crop (#270) — here the
    // full-frame identity, since `settings` has no crop set.
    let mut expected = settings.clone();
    expected.masks[0].components[0].anchor = Some(Crop::default());
    assert_eq!(reopened.primary_version(1).unwrap().develop, expected);
    assert_eq!(reopened.develop_history(version_id).unwrap().len(), 2);
}
