use super::*;
use rpe_catalog::{import::hash_file, NewAsset};

fn fixture(root: &Path) -> (Catalog, PathBuf, AssetId, String, PathBuf) {
    fs::create_dir_all(root).unwrap();
    let path = root.join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&path).unwrap();
    let original = root.join("card.dng");
    fs::write(&original, b"synthetic roll bytes").unwrap();
    let hash = hash_file(&original).unwrap();
    let relative = card_copy::copy_bytes_to_library(root, &original, &hash, || false).unwrap();
    card_copy::finish_import(root, &hash).unwrap();
    let new = |frame_index| NewAsset {
        path: root.join(&relative),
        filename: "card.dng".into(),
        content_hash: hash.clone(),
        file_size: 20,
        captured_at: None,
        metadata: serde_json::from_value(serde_json::json!({
            "make":"Test","model":"Camera","orientation":"Normal","width":16,"height":16,
            "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
            "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
        }))
        .unwrap(),
        develop: Default::default(),
        frame_index,
        import_id: None,
        roll_origin: None,
    };
    let id = catalog.insert_asset(&new(0)).unwrap();
    catalog.insert_asset(&new(1)).unwrap();
    let external = PhotoSource {
        hash: hash.clone(),
        relative: "card.dng".into(),
        grant: std::sync::Arc::new(crate::file_registry::Grant {
            name: "Card".into(),
            bookmark: b"test-grant".to_vec(),
            folder: true,
            managed: false,
        }),
    };
    Registry::default()
        .prepare(
            &path,
            vec![
                PhotoSource::managed(relative.clone(), hash.clone()),
                external,
            ],
        )
        .unwrap();
    Registry::commit(&path).unwrap();
    let dir = root.join(&relative).parent().unwrap().to_owned();
    fs::write(dir.join("card.xmp"), b"sidecar one").unwrap();
    fs::write(dir.join("card.dng.XMP"), b"sidecar two").unwrap();
    (catalog, path, id, hash, relative)
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            assert!(entry.file_type().unwrap().is_file());
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn original_rename_resumes_after_each_boundary_under_relocated_root() {
    for copied in [false, true] {
        for phase in [
            Boundary::Intent,
            Boundary::File,
            Boundary::Catalog,
            Boundary::Registry,
        ] {
            let temp = tempfile::tempdir().unwrap();
            let original_root = temp.path().join("first root");
            let (catalog, path, id, hash, relative) = fixture(&original_root);
            let error = rename_with(&catalog, &path, id, "card.dng", "Beach", |boundary| {
                if phase == boundary {
                    Err("simulated termination".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert!(
                matches!(error, RenameFailure::Published(error) if error == "simulated termination")
            );
            assert!(pending(&path).unwrap());
            drop(catalog);
            let relocated = temp.path().join("new root");
            if copied {
                use std::os::unix::fs::MetadataExt;
                copy_tree(&original_root, &relocated);
                let existing = if original_root.join(&relative).exists() {
                    relative.clone()
                } else {
                    relative.with_file_name("Beach.dng")
                };
                assert_ne!(
                    fs::metadata(original_root.join(&existing)).unwrap().ino(),
                    fs::metadata(relocated.join(&existing)).unwrap().ino()
                );
            } else {
                fs::rename(&original_root, &relocated).unwrap();
            }
            let path = relocated.join("FilesLibrary.json");
            assert!(resume(&path).unwrap());
            assert!(!resume(&path).unwrap());
            let catalog = catalog_session::open_local(&path).unwrap();
            let new = relative.with_file_name("Beach.dng");
            assert_eq!(hash_file(&relocated.join(&new)).unwrap(), hash);
            assert_eq!(
                fs::read(relocated.join(&new).with_extension("xmp")).unwrap(),
                b"sidecar one"
            );
            assert_eq!(
                fs::read(relocated.join(&new).with_file_name("Beach.dng.XMP")).unwrap(),
                b"sidecar two"
            );
            assert!(!relocated.join(&relative).exists());
            assert_eq!(
                private_copy::paths_for_hash(&catalog, &hash).unwrap(),
                [relocated.join(&new)]
            );
            assert_eq!(catalog.photo_summaries().unwrap().len(), 2);
            let registry = Registry::load(&path).unwrap();
            assert_eq!(registry.preferred_name(&hash), Some("Beach.dng"));
            let candidates = registry.candidates(&hash);
            assert_eq!(candidates.len(), 2);
            assert_eq!(candidates[1].grant.bookmark, b"test-grant");
            assert_eq!(
                fs::read(relocated.join("card.dng")).unwrap(),
                b"synthetic roll bytes"
            );
        }
    }
}

#[test]
fn original_rename_rejects_collisions_and_changed_bytes_before_any_move() {
    for filename in ["Beach.dng", "Beach.xmp", "Beach.dng.XMP", "unexpected.jpg"] {
        let temp = tempfile::tempdir().unwrap();
        let (catalog, path, id, _, relative) = fixture(temp.path());
        let original = temp.path().join(relative);
        let collision = original.with_file_name(filename);
        fs::write(&collision, b"unrelated bytes").unwrap();
        assert!(rename(&catalog, &path, id, "card.dng", "Beach").is_err());
        assert!(!pending(&path).unwrap());
        assert_eq!(fs::read(&original).unwrap(), b"synthetic roll bytes");
        assert_eq!(fs::read(collision).unwrap(), b"unrelated bytes");
    }
    let temp = tempfile::tempdir().unwrap();
    let (catalog, path, id, _, relative) = fixture(temp.path());
    let original = temp.path().join(relative);
    fs::write(&original, b"different bytes").unwrap();
    assert!(rename(&catalog, &path, id, "card.dng", "Beach").is_err());
    assert!(!pending(&path).unwrap());
    assert_eq!(fs::read(original).unwrap(), b"different bytes");
}

#[test]
fn backup_from_before_rename_restores_current_managed_binding_and_keeps_backup_immutable() {
    let temp = tempfile::tempdir().unwrap();
    let (catalog, path, id, hash, relative) = fixture(temp.path());
    let backup = crate::local_backup::create(&catalog, &path, false).unwrap();
    let saved_registry = temp
        .path()
        .join("CatalogBackups")
        .join(&backup.name)
        .join("registry.json");
    let bytes = fs::read(&saved_registry).unwrap();
    rename(&catalog, &path, id, "card.dng", "Beach").unwrap();
    crate::local_backup::restore(catalog, &path, &backup.name).unwrap();
    let registry = Registry::load(&path).unwrap();
    assert_eq!(registry.preferred_name(&hash), Some("Beach.dng"));
    let catalog = catalog_session::open_local(&path).unwrap();
    assert_eq!(
        private_copy::paths_for_hash(&catalog, &hash).unwrap(),
        [temp.path().join(relative.with_file_name("Beach.dng"))]
    );
    assert_eq!(fs::read(saved_registry).unwrap(), bytes);
}

#[test]
fn pending_rename_refuses_replaced_or_missing_family_and_blocks_catalog_backup() {
    let temp = tempfile::tempdir().unwrap();
    let (catalog, path, id, _, relative) = fixture(temp.path());
    assert!(
        rename_with(&catalog, &path, id, "card.dng", "Beach", |boundary| {
            if boundary == Boundary::File {
                Err("stop".into())
            } else {
                Ok(())
            }
        })
        .is_err()
    );
    assert!(crate::local_backup::create(&catalog, &path, false).is_err());
    let dir = temp.path().join(relative).parent().unwrap().to_owned();
    fs::write(dir.join("card.xmp"), b"unrelated edits").unwrap();
    drop(catalog);
    assert!(resume(&path).is_err());
    assert!(pending(&path).unwrap());
    assert_eq!(fs::read(dir.join("card.xmp")).unwrap(), b"unrelated edits");
    assert_eq!(
        fs::read(dir.join("Beach.dng")).unwrap(),
        b"synthetic roll bytes"
    );
    assert!(!dir.join("Beach.xmp").exists());
}

#[test]
fn external_only_original_and_symbolic_link_are_never_renamed() {
    let temp = tempfile::tempdir().unwrap();
    let (catalog, path, id, hash, relative) = fixture(temp.path());
    let original = temp.path().join(&relative);
    fs::remove_file(&original).unwrap();
    std::os::unix::fs::symlink(temp.path().join("card.dng"), &original).unwrap();
    assert!(rename(&catalog, &path, id, "card.dng", "Beach").is_err());
    assert!(!pending(&path).unwrap());
    assert!(fs::symlink_metadata(&original).unwrap().is_symlink());
    let external = Registry::load(&path).unwrap().candidates(&hash).remove(1);
    Registry::default().prepare(&path, vec![external]).unwrap();
    Registry::commit(&path).unwrap();
    assert!(rename(&catalog, &path, id, "card.dng", "Beach").is_err());
    assert_eq!(
        fs::read(temp.path().join("card.dng")).unwrap(),
        b"synthetic roll bytes"
    );
}

#[test]
fn copied_private_family_refuses_ambiguous_and_substituted_paths() {
    for fault in [
        "both-names",
        "changed-bytes",
        "symlink",
        "hard-link",
        "missing",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let initial = temp.path().join("initial");
        let (catalog, path, id, _, relative) = fixture(&initial);
        assert!(
            rename_with(&catalog, &path, id, "card.dng", "Beach", |boundary| {
                if boundary == Boundary::Intent {
                    Err("stop".into())
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        drop(catalog);
        let relocated = temp.path().join("copy");
        copy_tree(&initial, &relocated);
        let original = relocated.join(&relative);
        let sidecar = original.with_file_name("card.xmp");
        match fault {
            "both-names" => {
                fs::copy(&sidecar, sidecar.with_file_name("Beach.xmp")).unwrap();
            }
            "changed-bytes" => fs::write(&sidecar, b"sidecar bad").unwrap(),
            "symlink" => {
                fs::remove_file(&sidecar).unwrap();
                std::os::unix::fs::symlink(
                    initial.join(&relative).with_file_name("card.xmp"),
                    &sidecar,
                )
                .unwrap();
            }
            "hard-link" => {
                fs::remove_file(&sidecar).unwrap();
                fs::hard_link(initial.join(&relative).with_file_name("card.xmp"), &sidecar)
                    .unwrap();
            }
            "missing" => fs::remove_file(&sidecar).unwrap(),
            _ => unreachable!(),
        }
        let path = relocated.join("FilesLibrary.json");
        assert!(resume(&path).is_err(), "{fault}");
        assert!(pending(&path).unwrap());
        assert_eq!(fs::read(&original).unwrap(), b"synthetic roll bytes");
        assert!(!original.with_file_name("Beach.dng").exists());
        assert_eq!(
            fs::read(initial.join("card.dng")).unwrap(),
            b"synthetic roll bytes"
        );
    }
}

#[test]
fn completed_rename_receipt_recovers_final_sync_and_prevents_false_success() {
    for phase in [Boundary::Acknowledged, Boundary::AcknowledgementSynced] {
        let temp = tempfile::tempdir().unwrap();
        let (catalog, path, id, hash, relative) = fixture(temp.path());
        let failed = rename_with(&catalog, &path, id, "card.dng", "Beach", |boundary| {
            if boundary == phase {
                Err("interrupted final directory sync".into())
            } else {
                Ok(())
            }
        });
        assert!(matches!(failed, Err(RenameFailure::Published(_))));
        assert!(!pending(&path).unwrap());
        assert!(temp.path().join(COMPLETED).exists());
        assert_eq!(
            hash_file(&temp.path().join(relative.with_file_name("Beach.dng"))).unwrap(),
            hash
        );
        assert_eq!(
            Registry::load(&path).unwrap().preferred_name(&hash),
            Some("Beach.dng")
        );
        drop(catalog);
        assert!(resume(&path).unwrap());
        assert!(!resume(&path).unwrap());
        assert!(!temp.path().join(COMPLETED).exists());
        let catalog = catalog_session::open_local(&path).unwrap();
        assert!(matches!(
            rename(&catalog, &path, id, "card.dng", "Sea"),
            Err(RenameFailure::Refused(_))
        ));
        assert_eq!(
            Registry::load(&path).unwrap().preferred_name(&hash),
            Some("Beach.dng")
        );

        // A durable but unretired receipt from the earlier action must not
        // turn a later rejected rename into a misleading success.
        assert!(matches!(
            rename_with(&catalog, &path, id, "Beach.dng", "Sea", |boundary| {
                if boundary == Boundary::AcknowledgementSynced {
                    Err("stop before optional receipt cleanup".into())
                } else {
                    Ok(())
                }
            }),
            Err(RenameFailure::Published(_))
        ));
        assert!(temp.path().join(COMPLETED).exists());
        assert!(matches!(
            rename(&catalog, &path, id, "Beach.dng", "Shore"),
            Err(RenameFailure::Refused(_))
        ));
        assert!(!resume(&path).unwrap());
        assert_eq!(
            Registry::load(&path).unwrap().preferred_name(&hash),
            Some("Sea.dng")
        );
    }
}
