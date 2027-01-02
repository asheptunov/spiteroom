use super::*;
use crate::store::NewAsset;
use rpe_core::ProcessVersion::{V1, V2};

fn add(catalog: &Catalog, n: usize) -> AssetId {
    let metadata = rpe_core::ImageMetadata {
        make: "Test".into(),
        model: "Cam".into(),
        lens: None,
        iso: Some(100),
        shutter_speed: Some(0.01),
        aperture: Some(2.8),
        focal_length: Some(35.0),
        captured_at: None,
        orientation: rpe_core::Orientation::Normal,
        width: 100,
        height: 100,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 14,
        white_level: 16383,
        black_levels: vec![512.0; 4],
        wb_coeffs: [2.0, 1.0, 1.7, 1.0],
        color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    };
    catalog
        .insert_asset(&NewAsset {
            path: format!("/photos/{n}.arw").into(),
            filename: format!("{n}.arw"),
            content_hash: format!("hash {n}"),
            file_size: 1,
            captured_at: None,
            metadata,
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap()
}

fn edited() -> DevelopSettings {
    DevelopSettings {
        exposure: 0.5,
        ..Default::default()
    }
}

fn process(catalog: &Catalog, id: AssetId) -> Vec<ProcessVersion> {
    let versions = catalog.develop_versions(id).unwrap();
    versions.iter().map(|v| v.develop.process_version).collect()
}

#[test]
fn a_yes_switches_only_photos_without_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let ids: Vec<_> = (0..5).map(|n| add(&catalog, n)).collect();
    let [plain, changed, two, other, already] = ids[..] else {
        panic!()
    };
    catalog.update_develop(changed, &edited()).unwrap();
    // No edits in either version.
    catalog.create_develop_version(two).unwrap();
    // The selected version has no edits, but another one does.
    catalog.create_develop_version(other).unwrap();
    catalog.update_develop(other, &edited()).unwrap();
    let primary = catalog.develop_versions(other).unwrap()[0].id;
    catalog.select_develop_version(other, primary).unwrap();
    catalog
        .upgrade_process(catalog.active_develop_version(already).unwrap().id)
        .unwrap();

    assert_eq!(read(&catalog).unwrap(), None);
    assert_eq!(turn_on(&catalog).unwrap(), 2);
    assert_eq!(read(&catalog).unwrap(), Some(true));
    assert_eq!(process(&catalog, plain), [V2]);
    assert_eq!(process(&catalog, two), [V2, V2]);
    assert_eq!(process(&catalog, changed), [V1]);
    assert_eq!(process(&catalog, other), [V1, V1]);
    assert_eq!(process(&catalog, already), [V2]);
    let photo = catalog.get(plain).unwrap().unwrap();
    assert!(!photo.is_edited());
    let version = catalog.active_develop_version(plain).unwrap().id;
    assert_eq!(catalog.develop_history(version).unwrap().len(), 2);

    drop(catalog);
    let catalog = Catalog::open(&path).unwrap();
    assert_eq!(read(&catalog).unwrap(), Some(true));
    assert_eq!(turn_on(&catalog).unwrap(), 0);
    turn_off(&catalog).unwrap();
    assert_eq!(read(&catalog).unwrap(), Some(false));
    assert_eq!(process(&catalog, plain), [V2]);
}

#[test]
fn a_yes_backs_up_first_and_a_no_leaves_the_format_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    add(&catalog, 0);
    let format = || -> i32 {
        let sql = "PRAGMA user_version";
        catalog.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let backups = || crate::list_backups(&path).unwrap().len();
    let before = (format(), backups());
    turn_off(&catalog).unwrap();
    assert_eq!((format(), backups()), before);
    turn_on(&catalog).unwrap();
    let after = format();
    assert!(after > before.0);
    assert_eq!(backups(), before.1 + 1);

    // Old consent authorizes V2.1 in format 9, never an import-time upgrade.
    let catalog = Catalog::open_in_memory().unwrap();
    turn_on_with_version(&catalog, V2Minor::V2_1).unwrap();
    assert_eq!(ready_for_import(&catalog).unwrap(), Some(V2Minor::V2_1));
    assert_eq!(
        crate::compatibility::stored_v2_minor(&catalog).unwrap(),
        Some(V2Minor::V2_1)
    );
}

#[test]
fn the_first_v2_photo_can_be_an_edited_one() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("a.rpedb")).unwrap();
    let id = add(&catalog, 0);
    catalog.update_develop(id, &edited()).unwrap();
    assert_eq!(ready_for_import(&catalog).unwrap(), None);
    switch(&catalog, id).unwrap();
    assert_eq!(process(&catalog, id), [V1, V2]);
    assert_eq!(read(&catalog).unwrap(), None);
}

#[test]
fn a_failed_backup_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let id = add(&catalog, 0);
    let backups = crate::backup::backups_dir(&path);
    let _ = std::fs::remove_dir_all(&backups);
    std::fs::write(&backups, b"occupied").unwrap();
    assert!(turn_on(&catalog).is_err());
    assert_eq!(read(&catalog).unwrap(), None);
    assert_eq!(process(&catalog, id), [V1]);
}

#[test]
fn switching_an_edited_photo_keeps_the_edited_version() {
    let catalog = Catalog::open_in_memory().unwrap();
    let id = add(&catalog, 0);
    catalog.update_develop(id, &edited()).unwrap();
    let Switched::NewVersion(version) = switch(&catalog, id).unwrap() else {
        panic!("expected a new version")
    };
    assert_eq!(version.name, "V2");
    assert_eq!(version.develop.exposure, 0.5);
    assert_eq!(process(&catalog, id), [V1, V2]);
    assert_eq!(catalog.develop_versions(id).unwrap()[0].develop, edited());
    assert_eq!(catalog.active_develop_version(id).unwrap(), version);
    assert!(matches!(switch(&catalog, id).unwrap(), Switched::Already));

    let plain = add(&catalog, 1);
    assert!(matches!(
        switch(&catalog, plain).unwrap(),
        Switched::InPlace(_)
    ));
    assert_eq!(process(&catalog, plain), [V2]);
}

#[test]
fn a_second_connection_upgrades_while_the_app_has_it_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpedb");
    let app = Catalog::open(&path).unwrap();
    let ids: Vec<_> = (0..250).map(|n| add(&app, n)).collect();
    // Enough pages for more than one step of the backup.
    app.conn
        .execute_batch(
            "CREATE TABLE filler(b BLOB);
             INSERT INTO filler VALUES(randomblob(9000000));",
        )
        .unwrap();
    let mut seen = Vec::new();
    let worker = connect(&path).unwrap();
    let count = turn_on_with(&worker, &mut |now| seen.push(now)).unwrap();
    assert_eq!(count, 250);
    assert_eq!(process(&app, ids[249]), [V2]);
    assert_eq!(read(&app).unwrap(), Some(true));

    let reading = seen.iter().position(|p| *p == Progress::Reading).unwrap();
    let backup = &seen[..reading];
    assert!(backup.len() > 1, "{seen:?}");
    assert!(backup
        .iter()
        .all(|p| matches!(p, Progress::Backup(done, total) if done <= total)));
    let mut rest = [0, 100, 200, 250]
        .map(|n| Progress::Photos(n, 250))
        .to_vec();
    rest.push(Progress::Finishing);
    assert_eq!(seen[reading + 1..], rest);
    // A copy made in steps is complete.
    let copy = crate::list_backups(&path).unwrap().remove(0).path;
    let copy = Catalog::open(copy).unwrap();
    assert!(copy.check_deep().unwrap().is_clean());
    assert_eq!(copy.count().unwrap(), 250);
}
