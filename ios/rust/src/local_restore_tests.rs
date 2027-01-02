use super::*;
use crate::file_registry::PhotoSource;
use rpe_catalog::{DevelopAction, NewAsset, SnapshotSource};
use rpe_core::DevelopSettings;
use std::path::PathBuf;

fn add(catalog: &Catalog, path: &Path, name: &str, bytes: &[u8]) -> (i64, String, PathBuf) {
    let directory = root(path).unwrap();
    let original = directory.join(name);
    fs::write(&original, bytes).unwrap();
    let hash = hash_file(&original).unwrap();
    let relative = card_copy::copy_bytes_to_library(directory, &original, &hash, || false).unwrap();
    let asset = catalog
        .insert_asset(&NewAsset {
            path: directory.join(&relative),
            filename: name.into(),
            content_hash: hash.clone(),
            file_size: bytes.len() as u64,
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
        .unwrap();
    let registry = Registry::load(path).unwrap();
    registry
        .prepare(
            path,
            vec![PhotoSource::managed(relative.clone(), hash.clone())],
        )
        .unwrap();
    Registry::commit(path).unwrap();
    card_copy::finish_import(directory, &hash).unwrap();
    (asset, hash, relative)
}

#[test]
fn restore_preserves_versions_history_registry_and_newer_originals_at_every_commit_boundary() {
    for interruption in [None, Some(1), Some(2), Some(3)] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("FilesLibrary.json");
        let catalog = catalog_session::open_local(&path).unwrap();
        let (id, hash, _) = add(&catalog, &path, "first.dng", b"first synthetic photo");
        let version = catalog.create_develop_version(id).unwrap();
        let mut edit = version.develop.clone();
        edit.exposure = 0.75;
        catalog
            .commit_develop(version.id, &edit, DevelopAction::Auto)
            .unwrap();
        catalog
            .create_snapshot(version.id, SnapshotSource::Current, "Saved edit")
            .unwrap();
        let history = catalog.develop_history(version.id).unwrap().len();
        let first = create(&catalog, &path, false).unwrap();
        assert_eq!(first.photos, 1);
        let (_, newer_hash, newer_path) =
            add(&catalog, &path, "later.dng", b"later synthetic photo");
        let mut later = edit.clone();
        later.exposure = 1.25;
        catalog
            .commit_develop(version.id, &later, DevelopAction::Auto)
            .unwrap();
        let result = restore_with(catalog, &path, &first.name, |point| {
            if interruption == Some(point) {
                return Err(invalid("simulated process interruption"));
            }
            Ok(())
        });
        if interruption.is_some() {
            assert!(result.is_err());
            assert!(temp.path().join(INTENT).is_dir());
        } else {
            result.unwrap();
        }
        resume_restore(&path).unwrap();
        resume_restore(&path).unwrap();
        assert!(!temp.path().join(INTENT).exists());
        let catalog = catalog_session::open_local(&path).unwrap();
        let registry = Registry::load(&path).unwrap();
        assert_eq!(catalog.all_assets().unwrap().len(), 1);
        assert_eq!(catalog.develop_versions(id).unwrap().len(), 2);
        assert_eq!(catalog.develop_history(version.id).unwrap().len(), history);
        assert_eq!(
            catalog.develop_snapshots(version.id).unwrap()[0].name,
            "Saved edit"
        );
        assert_eq!(
            catalog
                .develop_versions(id)
                .unwrap()
                .into_iter()
                .find(|v| v.id == version.id)
                .unwrap()
                .develop,
            edit
        );
        assert_eq!(registry.len(), 1);
        assert!(!registry.candidates(&hash).is_empty());
        assert!(registry.candidates(&newer_hash).is_empty());
        assert_eq!(
            hash_file(&temp.path().join(&newer_path)).unwrap(),
            newer_hash
        );
        assert!(
            card_copy::recover_bytes(temp.path(), |_, _| false, || false)
                .unwrap()
                .is_empty()
        );
        let rollback = list(&path)
            .unwrap()
            .into_iter()
            .find(|entry| entry.before_restore)
            .unwrap();
        restore(catalog, &path, &rollback.name).unwrap();
        let restored = catalog_session::open_local(&path).unwrap();
        assert_eq!(restored.all_assets().unwrap().len(), 2);
        assert_eq!(
            restored
                .develop_versions(id)
                .unwrap()
                .into_iter()
                .find(|v| v.id == version.id)
                .unwrap()
                .develop,
            later
        );
        assert_eq!(Registry::load(&path).unwrap().len(), 2);
    }
}

#[test]
fn damaged_backup_is_refused_before_creating_restore_intent() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let backup = create(&catalog, &path, false).unwrap();
    let directory = temp.path().join(BACKUPS).join(&backup.name);
    fs::write(directory.join(REGISTRY), b"invalid registry").unwrap();
    assert!(restore(catalog, &path, &backup.name).is_err());
    assert!(!temp.path().join(INTENT).exists());
    assert!(catalog_session::open_local(&path).is_ok());
    assert_eq!(list(&path).unwrap().len(), 1);
}

#[test]
fn pending_publication_or_unmatched_registry_blocks_backup_but_empty_marker_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let original = temp.path().join("copy.dng");
    fs::write(&original, b"synthetic photo").unwrap();
    let hash = hash_file(&original).unwrap();
    let relative =
        card_copy::copy_bytes_to_library(temp.path(), &original, &hash, || false).unwrap();
    assert!(create(&catalog, &path, false)
        .unwrap_err()
        .to_string()
        .contains("interrupted imports"));
    fs::remove_file(temp.path().join(&relative)).unwrap();
    let before = create(&catalog, &path, false).unwrap();
    assert_eq!(before.photos, 0);
    Registry::load(&path)
        .unwrap()
        .prepare(&path, vec![PhotoSource::managed(relative, hash)])
        .unwrap();
    Registry::commit(&path).unwrap();
    assert!(create(&catalog, &path, false)
        .unwrap_err()
        .to_string()
        .contains("interrupted imports"));
}

#[allow(dead_code)]
#[path = "../../../crates/rpe-catalog/tests/support/dcp_fixture.rs"]
mod dcp_fixture;

#[test]
fn restored_resource_is_verified_and_merged_with_newer_resources() {
    use rpe_catalog::dcp::ProfileStore;
    use rpe_core::dcp::{CameraInput, CameraWhite};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let store = ProfileStore::for_catalog(catalog.path().unwrap());
    let camera = CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1.; 3]));
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.v2_minor = rpe_core::V2Minor::V2_1;
    let selected = temp.path().join("selected.dcp");
    fs::write(&selected, dcp_fixture::fixture(true, "Test Camera")).unwrap();
    let first = store.bind(&mut edit, &camera, &selected).unwrap();
    let backup = create(&catalog, &path, false).unwrap();
    fs::remove_file(
        temp.path()
            .join("dcp-profiles")
            .join(format!("{first}.dcp")),
    )
    .unwrap();
    // A different content-addressed resource may have been registered later.
    fs::write(&selected, dcp_fixture::with_curve("Test Camera")).unwrap();
    let second = store.bind(&mut edit, &camera, &selected).unwrap();
    assert_ne!(first, second);
    restore(catalog, &path, &backup.name).unwrap();
    assert!(store.name(first).is_ok());
    assert!(store.name(second).is_ok());
}
