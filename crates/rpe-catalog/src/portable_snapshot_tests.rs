use super::*;
use crate::{dcp::ProfileStore, DevelopAction, Flag, NewAsset};
use rpe_core::{
    dcp::{CameraInput, CameraWhite},
    DevelopSettings,
};

#[allow(dead_code)]
#[path = "../tests/support/dcp_fixture.rs"]
mod fixture;

fn asset(catalog: &Catalog, path: PathBuf) -> i64 {
    catalog
        .insert_asset(&NewAsset {
            path,
            filename: "photo.dng".into(),
            content_hash: "ab".repeat(32),
            file_size: 1000,
            captured_at: None,
            metadata: serde_json::from_value(serde_json::json!({
                "make":"Test","model":"Camera","orientation":"Normal","width":16,"height":16,
                "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
                "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
            }))
            .unwrap(),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap()
}

fn version(catalog: &Catalog) -> i32 {
    catalog
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn transfers_live_wal_and_history_resources_without_touching_source() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original.rpedb");
    let catalog = Catalog::open(&source).unwrap();
    let id = asset(&catalog, dir.path().join("offline.dng"));
    catalog
        .conn
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    let primary = catalog.primary_version(id).unwrap();
    let before = catalog.develop_history(primary.id).unwrap()[0].id;
    let profile = dir.path().join("selected.dcp");
    fs::write(&profile, fixture::fixture(true, "Test Camera")).unwrap();
    let camera = CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1.; 3]));
    let mut edit = primary.develop.clone();
    edit.upgrade_process();
    let profile_id = ProfileStore::for_catalog(&source)
        .bind(&mut edit, &camera, &profile)
        .unwrap();
    catalog
        .commit_develop(primary.id, &edit, DevelopAction::Auto)
        .unwrap();
    catalog.restore_history(primary.id, before).unwrap();
    catalog.set_rating(id, 4).unwrap();
    catalog.set_flag(id, Flag::Pick).unwrap();
    crate::management::save_library_state(&catalog, "{\"selection\":1}").unwrap();
    fs::write(dir.path().join("grants.json"), b"private grant").unwrap();
    let original_version = version(&catalog);
    let wal = dir.path().join("original.rpedb-wal");
    assert!(fs::metadata(&wal).unwrap().len() > 0);

    let transfer = dir.path().join("handoff");
    let exported = export(&catalog, &transfer).unwrap();
    assert!(transfer.join(MANIFEST).is_file());
    assert!(!transfer.join("grants.json").exists());
    reject_sidecars(&exported).unwrap();
    assert_eq!(version(&catalog), original_version);
    // The database remains editable while the transfer is retained.
    catalog.set_rating(id, 1).unwrap();
    let local = dir.path().join("local copy");
    let copied = import(&transfer, &local).unwrap();
    let received = Catalog::open(&copied).unwrap();
    let received_asset = received.get(id).unwrap().unwrap();
    assert_eq!(received_asset.cull.rating, 4);
    assert_eq!(received_asset.cull.flag, Flag::Pick);
    assert_eq!(version(&received), original_version);
    assert_eq!(
        received.develop_history(primary.id).unwrap(),
        catalog.develop_history(primary.id).unwrap()
    );
    assert_eq!(
        ProfileStore::for_catalog(&copied).name(profile_id).unwrap(),
        "Test Profile"
    );
    assert_eq!(
        crate::management::load_library_state(&received)
            .unwrap()
            .as_deref(),
        Some("{\"selection\":1}")
    );
    assert_eq!(catalog.get(id).unwrap().unwrap().cull.rating, 1);
}

#[test]
fn refuses_existing_destinations_incomplete_and_corrupted_transfers() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("original.rpedb")).unwrap();
    let transfer = dir.path().join("transfer");
    let copy = dir.path().join("copy");
    fs::create_dir(&transfer).unwrap();
    fs::write(transfer.join("keep"), b"user data").unwrap();
    assert!(export(&catalog, &transfer).is_err());
    assert_eq!(fs::read(transfer.join("keep")).unwrap(), b"user data");
    assert!(import(&transfer, &copy).is_err());
    assert!(!copy.exists());
    let completed = dir.path().join("completed");
    let database = export(&catalog, &completed).unwrap();
    fs::create_dir(&copy).unwrap();
    fs::write(copy.join("keep"), b"other catalog").unwrap();
    assert!(import(&completed, &copy).is_err());
    assert_eq!(fs::read(copy.join("keep")).unwrap(), b"other catalog");
    fs::remove_dir_all(copy).unwrap();
    fs::write(database, b"damaged").unwrap();
    let copy = dir.path().join("copy");
    assert!(import(&completed, &copy).is_err());
    assert!(!copy.exists());
}

#[test]
fn damaged_registered_profile_stops_export_and_preserves_source() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original.rpedb");
    let catalog = Catalog::open(&source).unwrap();
    let profile = dir.path().join("selected.dcp");
    fs::write(&profile, fixture::fixture(true, "Test Camera")).unwrap();
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    let camera = CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1.; 3]));
    let id = ProfileStore::for_catalog(&source)
        .bind(&mut edit, &camera, &profile)
        .unwrap();
    let resource = dir.path().join("dcp-profiles").join(format!("{id}.dcp"));
    fs::write(&resource, b"changed").unwrap();
    let transfer = dir.path().join("transfer");
    assert!(export(&catalog, &transfer).is_err());
    assert!(!transfer.exists());
    assert_eq!(fs::read(resource).unwrap(), b"changed");
}

#[cfg(unix)]
#[test]
fn rejects_linked_database_and_unexpected_sqlite_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("original.rpedb")).unwrap();
    let transfer = dir.path().join("transfer");
    let database = export(&catalog, &transfer).unwrap();
    let copy = dir.path().join("copy");
    let sidecar = transfer.join("Library.rpedb-wal");
    fs::write(&sidecar, []).unwrap();
    assert!(import(&transfer, &copy).is_err());
    fs::remove_file(sidecar).unwrap();
    let outside = dir.path().join("outside.rpedb");
    fs::rename(&database, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, database).unwrap();
    assert!(import(&transfer, &copy).is_err());
    assert!(!copy.exists());
}

#[test]
fn rejects_newer_schema_and_damaged_profile_in_a_completed_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original.rpedb");
    let catalog = Catalog::open(&source).unwrap();
    let selected = dir.path().join("selected.dcp");
    fs::write(&selected, fixture::fixture(true, "Test Camera")).unwrap();
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    let camera = CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1.; 3]));
    let id = ProfileStore::for_catalog(&source)
        .bind(&mut edit, &camera, &selected)
        .unwrap();
    let transfer = dir.path().join("transfer");
    let database = export(&catalog, &transfer).unwrap();
    let copy = dir.path().join("copy");
    let profile = transfer.join("dcp-profiles").join(format!("{id}.dcp"));
    fs::write(&profile, b"damaged").unwrap();
    assert!(import(&transfer, &copy).is_err());
    assert!(!copy.exists());
    fs::copy(&selected, profile).unwrap();
    Connection::open(&database)
        .unwrap()
        .pragma_update(None, "user_version", crate::MAX_READABLE_SCHEMA + 1)
        .unwrap();
    let mut manifest = read_manifest(&transfer).unwrap();
    manifest.database_sha256 = crate::import::hash_file(&database).unwrap();
    fs::write(
        transfer.join(MANIFEST),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        import(&transfer, &copy),
        Err(CatalogError::SchemaTooNew(_, _))
    ));
    assert!(!copy.exists());
    assert_eq!(version(&catalog), crate::SCHEMA_VERSION);
}
