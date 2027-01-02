use super::*;

#[test]
fn failed_commit_preserves_working_recipe_and_retries_as_one_history_step() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("fixture.dng");
    std::fs::write(
        &original,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
    )
    .unwrap();
    let path = directory.path().join("catalog.rpedb");
    let catalog = Rc::new(Catalog::open(&path).unwrap());
    let id =
        rpe_catalog::import::import_files(&catalog, &[original], rpe_catalog::RollPolicy::First)
            .unwrap()
            .imported[0];
    let asset = catalog.get(id).unwrap().unwrap();
    let version = asset.versions.active_version_id;
    let steps = history_steps(&catalog, version).unwrap().len();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;").unwrap();
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    edits.working_mut().crop = Some(rpe_core::Crop {
        x: 0.1,
        width: 0.8,
        ..Default::default()
    });
    let target = edits.working().clone();
    assert!(!edits.commit_as(DevelopAction::Crop));
    assert_eq!(history_steps(&catalog, version).unwrap().len(), steps);
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, asset.develop);
    assert_eq!(edits.working(), &target);
    edits.working_mut().contrast = 75.;
    edits.freeze_failed();
    assert_eq!(edits.working(), &target);
    assert!(edits.error().is_some());
    connection
        .execute_batch("DROP TRIGGER refuse_history;")
        .unwrap();
    assert!(!edits.commit());
    assert!(edits.retry_failed());
    assert!(edits.error().is_none());
    assert_eq!(history_steps(&catalog, version).unwrap().len(), steps + 1);
    assert_eq!(
        history_steps(&catalog, version).unwrap()[0].action_key,
        "crop"
    );
    drop(edits);
    drop(connection);
    drop(catalog);
    let catalog = Rc::new(Catalog::open(&path).unwrap());
    let mut edits =
        EditHistory::from_catalog(catalog.clone(), &catalog.get(id).unwrap().unwrap()).unwrap();
    assert_eq!(edits.working(), &target);
    assert!(edits.undo());
    assert_eq!(edits.working(), &asset.develop);
}

fn fixture() -> (tempfile::TempDir, Rc<Catalog>, Asset) {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("fixture.dng");
    std::fs::write(
        &original,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
    )
    .unwrap();
    let catalog = Rc::new(Catalog::open(directory.path().join("catalog.rpedb")).unwrap());
    let id =
        rpe_catalog::import::import_files(&catalog, &[original], rpe_catalog::RollPolicy::First)
            .unwrap()
            .imported[0];
    let asset = catalog.get(id).unwrap().unwrap();
    (directory, catalog, asset)
}

#[test]
fn scene_checkpoint_recovers_pending_edit_without_another_frame_and_clears_after_save() {
    use crate::pending_journal as journal;
    let (_dir, catalog, asset) = fixture();
    let path = journal::path(catalog.path().unwrap());
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    edits.working_mut().exposure = 1.25;
    edits.publish(DevelopAction::Auto);
    assert!(!path.exists());
    journal::checkpoint();
    journal::await_write();
    let candidate = journal::read(&path).unwrap().unwrap();
    drop(edits);
    let mut restored = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    assert!(restored.recover(&candidate).unwrap());
    assert_eq!(restored.working().exposure, 1.25);
    assert!(restored.save_failed());
    assert!(!restored.commit());
    assert!(restored.retry_failed());
    let updated = catalog.get(asset.id).unwrap().unwrap();
    let mut reopened = EditHistory::from_catalog(catalog.clone(), &updated).unwrap();
    assert!(!reopened.recover(&candidate).unwrap()); // commit won before cleanup
    restored.publish(DevelopAction::Auto);
    journal::await_write();
    assert!(!path.exists());
}

#[test]
fn checkpoint_rejects_different_catalog_and_changed_history_and_discard_clears() {
    use crate::pending_journal as journal;
    let (_dir, catalog, asset) = fixture();
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    edits.working_mut().exposure = 2.0;
    edits.publish(DevelopAction::Auto);
    journal::checkpoint();
    journal::await_write();
    let path = journal::path(catalog.path().unwrap());
    let candidate = journal::read(&path).unwrap().unwrap();
    let (_other_dir, other_catalog, other_asset) = fixture();
    let mut other = EditHistory::from_catalog(other_catalog, &other_asset).unwrap();
    assert!(other.recover(&candidate).is_err());
    let mut changed = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    changed.working_mut().contrast = 20.0;
    assert!(changed.commit());
    let changed_asset = catalog.get(asset.id).unwrap().unwrap();
    let mut changed = EditHistory::from_catalog(catalog.clone(), &changed_asset).unwrap();
    assert!(changed.recover(&candidate).is_err());
    assert_eq!(changed.working().contrast, 20.0);
    assert!(path.exists());
    journal::discard_file(&path).unwrap();
    std::fs::write(&path, b"invalid checkpoint").unwrap();
    assert!(journal::read(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"invalid checkpoint");
    journal::discard_file(&path).unwrap();
    edits.cancel_pending();
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    assert!(!path.exists());
}

#[test]
fn failed_undo_retries_once_and_discard_restores_catalog_recipe() {
    let (_dir, catalog, asset) = fixture();
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    edits.working_mut().exposure = 3.0;
    assert!(edits.commit());
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    assert!(!edits.undo());
    assert!(edits.save_failed());
    assert_eq!(edits.working().exposure, 3.0);
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    assert!(!edits.commit());
    assert!(edits.retry_failed());
    assert_eq!(edits.working().exposure, 0.0);
    assert!(edits.redo());
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    edits.working_mut().contrast = 50.0;
    assert!(!edits.commit());
    edits.discard_failed().unwrap();
    assert_eq!(edits.working().exposure, 3.0);
    assert_eq!(edits.working().contrast, 0.0);
    assert!(!edits.save_failed());
}

#[test]
fn unavailable_recovery_storage_reports_failure_and_can_retry() {
    use crate::pending_journal as journal;
    let (_dir, catalog, asset) = fixture();
    let path = journal::path(catalog.path().unwrap());
    std::fs::create_dir(&path).unwrap();
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    let mut edits = EditHistory::from_catalog(catalog, &asset).unwrap();
    edits.working_mut().exposure = 1.0;
    assert!(!edits.commit());
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    assert!(journal::error().is_some());
    assert_eq!(edits.working().exposure, 1.0);
    std::fs::remove_dir(&path).unwrap();
    journal::checkpoint();
    journal::await_write();
    assert!(journal::error().is_none());
    assert!(journal::read(&path).unwrap().is_some());
    edits.discard_failed().unwrap();
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    assert!(!journal::clearing());
    assert!(!path.exists());
}

#[test]
fn retry_read_failure_retains_undo_action_and_newer_catalog_edits_are_not_overwritten() {
    let (_dir, catalog, asset) = fixture();
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    edits.working_mut().exposure = 1.0;
    assert!(edits.commit());
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    assert!(!edits.undo());
    db.execute_batch(
        "DROP TRIGGER refuse_history; ALTER TABLE develop_history RENAME TO hidden_history;",
    )
    .unwrap();
    assert!(!edits.retry_failed());
    assert!(edits.save_failed());
    db.execute_batch("ALTER TABLE hidden_history RENAME TO develop_history;")
        .unwrap();
    assert!(edits.retry_failed());
    assert_eq!(edits.working().exposure, 0.0);
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    edits.working_mut().exposure = 2.0;
    assert!(!edits.commit());
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    let mut newer = catalog.get(asset.id).unwrap().unwrap().develop;
    newer.exposure = 3.0;
    catalog
        .commit_develop(
            asset.versions.active_version_id,
            &newer,
            DevelopAction::Auto,
        )
        .unwrap();
    assert!(!edits.retry_failed());
    assert!(edits.save_failed());
    assert_eq!(
        catalog.get(asset.id).unwrap().unwrap().develop.exposure,
        3.0
    );
    assert_eq!(edits.discard_failed().unwrap(), DiscardOutcome::Reloaded);
    assert_eq!(edits.working().exposure, 3.0);
}

#[test]
fn saved_edit_can_continue_after_cleanup_failure_but_discard_conflict_requires_ack() {
    use crate::pending_journal as journal;
    let (_dir, catalog, asset) = fixture();
    let path = journal::path(catalog.path().unwrap());
    std::fs::create_dir(&path).unwrap();
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    let mut edits = EditHistory::from_catalog(catalog, &asset).unwrap();
    edits.working_mut().exposure = 1.5;
    assert!(!edits.commit());
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    assert!(edits.retry_failed());
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    assert!(journal::clearing());
    assert!(journal::can_continue_cleanup());
    journal::continue_cleanup();
    assert!(!journal::clearing());
    journal::start_clear(path.clone(), false);
    journal::await_write();
    assert!(journal::clearing());
    assert!(!journal::can_continue_cleanup());
    std::fs::remove_dir(path).unwrap();
    journal::retry_clear();
    journal::await_write();
    assert!(!journal::clearing());
}

#[test]
fn recovered_undo_requires_matching_latest_history_action() {
    use crate::pending_journal as journal;
    let (_dir, catalog, asset) = fixture();
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    edits.working_mut().exposure = 1.0;
    assert!(edits.commit());
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    assert!(!edits.undo());
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    let path = journal::path(catalog.path().unwrap());
    let candidate = journal::read(&path).unwrap().unwrap();
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    catalog
        .commit_develop(
            asset.versions.active_version_id,
            &candidate.target,
            DevelopAction::Auto,
        )
        .unwrap();
    let updated = catalog.get(asset.id).unwrap().unwrap();
    let mut reopened = EditHistory::from_catalog(catalog.clone(), &updated).unwrap();
    assert!(reopened.recover(&candidate).is_err());
    assert!(path.exists());
    edits.discard_failed().unwrap();
    edits.publish(DevelopAction::Auto);
    journal::await_write();
    assert!(!path.exists());
}

#[test]
fn discard_retires_catalog_if_file_identity_changed() {
    let (dir, catalog, asset) = fixture();
    let path = catalog.path().unwrap().to_owned();
    let mut edits = EditHistory::from_catalog(catalog, &asset).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    edits.working_mut().exposure = 2.0;
    assert!(!edits.commit());
    drop(db);
    std::fs::rename(&path, dir.path().join("moved.rpedb")).unwrap();
    std::fs::write(&path, b"replacement file").unwrap();
    assert!(!edits.retry_failed());
    assert_eq!(
        edits.discard_failed().unwrap(),
        DiscardOutcome::RetireCatalog
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"replacement file");
}

#[test]
fn discard_retires_photo_if_frame_identity_changed() {
    let (_dir, catalog, asset) = fixture();
    let mut edits = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    let db = rusqlite::Connection::open(catalog.path().unwrap()).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    edits.working_mut().exposure = 2.0;
    assert!(!edits.commit());
    db.execute("UPDATE assets SET frame_index = 1 WHERE id = ?", [asset.id])
        .unwrap();
    assert!(!edits.retry_failed());
    assert_eq!(edits.discard_failed().unwrap(), DiscardOutcome::RetirePhoto);
    let changed = catalog.get(asset.id).unwrap().unwrap();
    assert_eq!(changed.content_hash, asset.content_hash);
    assert_eq!(changed.frame_index, 1);
    assert_eq!(changed.develop, asset.develop);
}
