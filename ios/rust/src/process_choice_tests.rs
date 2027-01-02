use super::*;
use rpe_core::Profile;

fn legacy_photo(dir: &tempfile::TempDir) -> (Rc<Catalog>, Asset) {
    let original = dir.path().join("fixture.dng");
    std::fs::write(
        &original,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
    )
    .unwrap();
    let catalog = Rc::new(Catalog::open(dir.path().join("catalog.rpedb")).unwrap());
    let report =
        rpe_catalog::import::import_files(&catalog, &[original], rpe_catalog::RollPolicy::First)
            .unwrap();
    let asset = catalog.get(report.imported[0]).unwrap().unwrap();
    assert_eq!(asset.develop.process_version, ProcessVersion::V1);
    (catalog, asset)
}

#[test]
fn legacy_unedited_photo_upgrades_in_place_and_can_undo() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, asset) = legacy_photo(&dir);
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    assert!(history.can_switch_process());
    let target = history.process_target().unwrap();
    assert!(target.backs_up_catalog);
    assert!(!target.edited);
    // Preparing the confirmation has no catalog-wide effects.
    assert_eq!(v2_choice::read(&catalog).unwrap(), None);
    assert!(compatibility::needs_process_upgrade(&catalog).unwrap());
    assert_eq!(
        catalog.get(asset.id).unwrap().unwrap().develop,
        asset.develop
    );
    target.switch(&mut |_| {}).unwrap();
    history.reload_process().unwrap();
    let after = catalog.get(asset.id).unwrap().unwrap();
    assert_eq!(
        after.versions.active_version_id,
        asset.versions.active_version_id
    );
    assert_eq!(after.versions.version_count, 1);
    assert_eq!(history.working().v2_minor, V2Minor::V2_1);
    assert!(!history.can_switch_process());
    assert_eq!(history.working().process_version, ProcessVersion::V2);
    assert_eq!(v2_choice::read(&catalog).unwrap(), None);
    assert_eq!(compatibility::SHARED_WRITE_SCHEMA, 9);
    assert!(!compatibility::needs_process_upgrade(&catalog).unwrap());
    assert!(history.undo());
    assert_eq!(history.working(), &asset.develop);
    assert!(!history.can_reset());
    history.working_mut().exposure = 0.5;
    assert!(history.commit());
    assert!(history.reset());
    assert_eq!(history.working().process_version, ProcessVersion::V1);
    drop(history);
    drop(catalog);
    // SQLite stores user_version at bytes 60–63 of its database header.
    // Closing the last connection also checkpoints the WAL before inspection.
    let bytes = std::fs::read(dir.path().join("catalog.rpedb")).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[60..64].try_into().unwrap()), 9);
}

#[test]
fn legacy_edited_photo_gets_new_v2_version_keeps_pending_edit_and_profile() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, asset) = legacy_photo(&dir);
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    history.working_mut().set_profile(Profile::Monochrome);
    history.working_mut().exposure = 1.25;
    // Opening the prompt settles the current gesture before the new version.
    let target = history.process_target().unwrap();
    assert!(target.edited);
    let before = history.working().clone();
    target.switch(&mut |_| {}).unwrap();
    history.reload_process().unwrap();
    let after = catalog.get(asset.id).unwrap().unwrap();
    assert_eq!(after.versions.version_count, 2);
    assert_ne!(
        after.versions.active_version_id,
        asset.versions.active_version_id
    );
    assert_eq!(after.develop.process_version, ProcessVersion::V2);
    assert_eq!(after.develop.v2_minor, V2Minor::V2_1);
    assert_eq!(after.develop.exposure, 1.25);
    assert_eq!(after.develop.profile, Profile::Monochrome);
    assert_eq!(&after.develop, history.working());
    assert!(target.switch(&mut |_| {}).is_err());
    history.working_mut().set_profile(Profile::Linear);
    assert!(history.commit());
    assert!(history.undo());
    assert_eq!(history.working().profile, Profile::Monochrome);
    history
        .version_action(version_history::VersionAction::Select(
            asset.versions.active_version_id,
        ))
        .unwrap();
    assert_eq!(history.working(), &before);
    drop(history);
    drop(catalog);
    let reopened = Catalog::open(dir.path().join("catalog.rpedb")).unwrap();
    assert_eq!(reopened.get(asset.id).unwrap().unwrap().develop, before);
}

#[test]
fn upgrade_confirmation_blocks_failed_pending_edits_and_newer_history() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, asset) = legacy_photo(&dir);
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    history.working_mut().exposure = 1.0;
    assert!(history.process_target().is_err());
    assert!(history.save_failed());
    assert!(!history.can_switch_process());
    assert!(compatibility::needs_process_upgrade(&catalog).unwrap());
    assert_eq!(
        catalog.get(asset.id).unwrap().unwrap().develop,
        asset.develop
    );
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    assert!(history.retry_failed());
    let target = history.process_target().unwrap();
    let mut newer = catalog.get(asset.id).unwrap().unwrap().develop;
    newer.exposure = 2.0;
    catalog
        .commit_develop(
            asset.versions.active_version_id,
            &newer,
            DevelopAction::Auto,
        )
        .unwrap();
    assert!(target.switch(&mut |_| {}).is_err());
    assert!(compatibility::needs_process_upgrade(&catalog).unwrap());
    assert_eq!(catalog.get(asset.id).unwrap().unwrap().develop, newer);
}
