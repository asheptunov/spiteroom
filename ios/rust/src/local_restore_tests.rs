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
    for interruption in [
        None,
        Some(Boundary::ResourcesSynced),
        Some(Boundary::DatabaseRenamed),
        Some(Boundary::DatabaseSynced),
        Some(Boundary::RegistryRenamed),
        Some(Boundary::RegistrySynced),
    ] {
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
            let stage = temp.path().join(INTENT);
            if matches!(
                interruption,
                Some(
                    Boundary::DatabaseRenamed
                        | Boundary::DatabaseSynced
                        | Boundary::RegistryRenamed
                        | Boundary::RegistrySynced
                )
            ) {
                assert!(!stage.join(SNAPSHOT).join(DATABASE).exists());
            }
            if matches!(
                interruption,
                Some(Boundary::RegistryRenamed | Boundary::RegistrySynced)
            ) {
                assert!(!stage.join(REGISTRY).exists());
            }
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
    let raw = rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 32 * 16]);
    fs::write(&original, &raw).unwrap();
    let hash = hash_file(&original).unwrap();
    let relative =
        card_copy::copy_bytes_to_library(temp.path(), &original, &hash, || false).unwrap();
    assert!(create(&catalog, &path, false)
        .unwrap_err()
        .to_string()
        .contains("interrupted imports"));
    let copied = temp.path().join(&relative);
    fs::write(&copied, b"damaged original").unwrap();
    let before = create(&catalog, &path, false).unwrap();
    assert_eq!(before.photos, 0);
    assert_eq!(fs::read(&copied).unwrap(), b"damaged original");
    assert!(card_copy::pending_import(temp.path(), &hash));
    fs::remove_file(&copied).unwrap();
    assert!(create(&catalog, &path, false).is_ok());
    // A hash-valid file may still be an unreadable RAW. Its bytes and marker
    // are retained, but it has no recoverable import intent.
    let invalid_source = temp.path().join("invalid.dng");
    fs::write(&invalid_source, b"invalid RAW bytes").unwrap();
    let invalid_hash = hash_file(&invalid_source).unwrap();
    let invalid_relative =
        card_copy::copy_bytes_to_library(temp.path(), &invalid_source, &invalid_hash, || false)
            .unwrap();
    assert!(create(&catalog, &path, false).is_ok());
    assert_eq!(
        hash_file(&temp.path().join(invalid_relative)).unwrap(),
        invalid_hash
    );
    assert!(card_copy::pending_import(temp.path(), &invalid_hash));
    Registry::load(&path)
        .unwrap()
        .prepare(&path, vec![PhotoSource::managed(relative, hash)])
        .unwrap();
    Registry::commit(&path).unwrap();
    assert!(create(&catalog, &path, false)
        .unwrap_err()
        .to_string()
        .contains("haven't been imported"));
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
    let interrupted = restore_with(catalog, &path, &backup.name, |point| {
        if point == Boundary::ResourceLinked {
            return Err(io::Error::from(io::ErrorKind::StorageFull).into());
        }
        Ok(())
    });
    assert!(interrupted.is_err());
    assert!(temp.path().join(INTENT).is_dir());
    assert!(store.name(first).is_ok());
    assert!(resume_restore(&path).unwrap());
    assert!(store.name(first).is_ok());
    assert!(store.name(second).is_ok());
}

#[test]
fn storage_full_before_intent_preserves_current_catalog_and_cleans_only_owned_work() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let chosen = create(&catalog, &path, false).unwrap();
    let (id, _, _) = add(&catalog, &path, "current.dng", b"current photo");
    let backup_root = temp.path().join(BACKUPS);
    let abandoned = temp.path().join(BACKUP_PREPARING).join("backup-Abandoned");
    fs::create_dir_all(&abandoned).unwrap();
    let damaged_complete = backup_root.join("backup-Damaged");
    fs::create_dir(&damaged_complete).unwrap();
    fs::write(damaged_complete.join("damaged"), b"keep").unwrap();
    fs::write(abandoned.join("unfinished"), b"partial").unwrap();
    let unrelated = temp.path().join("unrelated");
    fs::create_dir(&unrelated).unwrap();
    let result = restore_with(catalog, &path, &chosen.name, |point| {
        if point == Boundary::Prepared {
            // Simulate another uncompleted backup staging directory left by
            // termination alongside the prepared restore.
            fs::create_dir_all(&abandoned)?;
            fs::write(abandoned.join("unfinished"), b"partial")?;
            return Err(io::Error::from(io::ErrorKind::StorageFull).into());
        }
        Ok(())
    });
    assert!(result.is_err());
    assert!(temp.path().join(PREPARING).exists());
    assert!(!temp.path().join(INTENT).exists());
    assert!(!resume_restore(&path).unwrap());
    assert!(!temp.path().join(PREPARING).exists());
    assert!(!abandoned.exists());
    assert_eq!(fs::read(damaged_complete.join("damaged")).unwrap(), b"keep");
    assert!(unrelated.is_dir());
    assert_eq!(list(&path).unwrap().len(), 2);
    let catalog = catalog_session::open_local(&path).unwrap();
    assert!(catalog.get(id).unwrap().is_some());
    assert_eq!(Registry::load(&path).unwrap().len(), 1);
}

#[test]
fn nonempty_catalog_with_missing_registry_cannot_be_backed_up() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    add(&catalog, &path, "current.dng", b"current photo");
    fs::remove_file(&path).unwrap();
    assert!(create(&catalog, &path, false)
        .unwrap_err()
        .to_string()
        .contains("source access is missing"));
    assert!(list(&path).unwrap().is_empty());
}

#[test]
fn pending_develop_recovery_blocks_backup_and_restore_until_resolved() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let backup = create(&catalog, &path, false).unwrap();
    let checkpoint = crate::pending_journal::path(catalog.path().unwrap());
    fs::write(&checkpoint, b"pending edit checkpoint").unwrap();
    assert!(create(&catalog, &path, false)
        .unwrap_err()
        .to_string()
        .contains("pending edit recovery"));
    assert!(restore(catalog, &path, &backup.name).is_err());
    assert_eq!(fs::read(&checkpoint).unwrap(), b"pending edit checkpoint");
    assert!(!temp.path().join(INTENT).exists());
    assert!(!resume_restore(&path).unwrap());
    assert!(checkpoint.exists());
}

#[test]
fn create_online_keeps_primary_connection_and_captures_committed_edits() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let (id, _, _) = add(&catalog, &path, "current.dng", b"current photo");
    let active = catalog.active_develop_version(id).unwrap();
    let mut edit = active.develop;
    edit.exposure = 0.5;
    catalog
        .commit_develop(active.id, &edit, DevelopAction::Auto)
        .unwrap();
    let backup = create_online(&path).unwrap();
    let snapshot = temp.path().join(BACKUPS).join(backup.name).join(SNAPSHOT);
    let copied = portable_snapshot::import(&snapshot, &temp.path().join("verify-copy")).unwrap();
    let captured = rpe_catalog::management::open_existing(&copied).unwrap().0;
    assert_eq!(captured.active_develop_version(id).unwrap().develop, edit);
    edit.exposure = 1.0;
    catalog
        .commit_develop(active.id, &edit, DevelopAction::Auto)
        .unwrap();
    assert_eq!(catalog.active_develop_version(id).unwrap().develop, edit);
    assert_eq!(
        captured
            .active_develop_version(id)
            .unwrap()
            .develop
            .exposure,
        0.5
    );
}

#[test]
fn dangling_resource_links_are_refused_before_restore_commit() {
    let temp = tempfile::tempdir().unwrap();
    let snapshot = temp.path().join("snapshot");
    fs::create_dir(&snapshot).unwrap();
    let source = snapshot.join("dcp-profiles");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("raw"), b"verified synthetic resource").unwrap();
    let hash = hash_file(&source.join("raw")).unwrap();
    let name = format!("{hash}.dcp");
    fs::rename(source.join("raw"), source.join(&name)).unwrap();
    let resources = inventory(&snapshot).unwrap();
    let target = temp.path().join("dcp-profiles");
    let outside = temp.path().join("missing-resource");
    std::os::unix::fs::symlink(&outside, &target).unwrap();
    assert!(merge_resources(temp.path(), &snapshot, &resources, false, &|_| Ok(())).is_err());
    fs::remove_file(&target).unwrap();
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&outside, target.join(&name)).unwrap();
    assert!(merge_resources(temp.path(), &snapshot, &resources, false, &|_| Ok(())).is_err());
    assert!(fs::symlink_metadata(target.join(&name))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn backup_counts_missing_bindings_and_preserves_all_catalog_rows() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let (_, first_hash, first_relative) = add(&catalog, &path, "first.dng", b"first photo");
    let (_, second_hash, second_relative) = add(&catalog, &path, "second.dng", b"second photo");
    Registry::default()
        .prepare(
            &path,
            vec![PhotoSource::managed(first_relative, first_hash.clone())],
        )
        .unwrap();
    Registry::commit(&path).unwrap();
    let backup = create(&catalog, &path, false).unwrap();
    assert_eq!(backup.photos, 2);
    assert_eq!(backup.missing_sources, 1);
    assert_eq!(list(&path).unwrap()[0].missing_sources, 1);
    Registry::load(&path)
        .unwrap()
        .prepare(
            &path,
            vec![PhotoSource::managed(
                second_relative.clone(),
                second_hash.clone(),
            )],
        )
        .unwrap();
    Registry::commit(&path).unwrap();
    restore(catalog, &path, &backup.name).unwrap();
    let restored = catalog_session::open_local(&path).unwrap();
    assert_eq!(restored.all_assets().unwrap().len(), 2);
    let registry = Registry::load(&path).unwrap();
    assert!(!registry.candidates(&first_hash).is_empty());
    assert!(registry.candidates(&second_hash).is_empty());
    assert_eq!(
        hash_file(&temp.path().join(second_relative)).unwrap(),
        second_hash
    );
}
