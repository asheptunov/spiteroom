#[path = "../src/file_registry.rs"]
mod file_registry;

use file_registry::{Grant, PhotoSource, Registry};

fn source(name: &str, bookmark: &[u8], hash: &str) -> PhotoSource {
    PhotoSource {
        grant: std::sync::Arc::new(Grant {
            name: name.into(),
            bookmark: bookmark.to_vec(),
            folder: false,
            managed: false,
        }),
        relative: Default::default(),
        hash: hash.into(),
    }
}

#[test]
fn rebind_same_hash_after_relaunch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("FilesLibrary.json");
    let original = source("original.arw", b"initial grant", "hash1");
    let other = source("second.arw", b"other grant", "hash2");
    let registry = Registry::load(&path).unwrap();
    registry
        .prepare(&path, vec![original, other.clone()])
        .unwrap();
    Registry::commit(&path).unwrap();

    let registry = Registry::load(&path).unwrap();
    let renamed = source("renamed.arw", b"new grant", "hash1");
    registry.prepare(&path, vec![renamed.clone()]).unwrap();
    Registry::commit(&path).unwrap();

    let registry = Registry::load(&path).unwrap();
    let photos = (0..registry.len())
        .map(|index| registry.photo(index))
        .collect::<Vec<_>>();
    assert_eq!(photos.len(), 2);
    assert_eq!(photos[0].name(), "renamed.arw");
    assert!(photos[0] == renamed);
    assert!(photos[1] == other);
}

#[test]
fn shared_folder_grant_serializes_once_and_interrupted_import_does_not_replace_library() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("FilesLibrary.json");
    let grant = std::sync::Arc::new(Grant {
        name: "folder".into(),
        bookmark: b"shared grant".to_vec(),
        folder: true,
        managed: false,
    });
    let original = PhotoSource {
        grant: grant.clone(),
        relative: "one.arw".into(),
        hash: "hash1".into(),
    };
    let second = PhotoSource {
        grant,
        relative: "two.arw".into(),
        hash: "hash2".into(),
    };
    let registry = Registry::load(&path).unwrap();
    registry.prepare(&path, vec![original, second]).unwrap();
    Registry::commit(&path).unwrap();

    let content: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(content["sources"].as_array().unwrap().len(), 1);
    let registry = Registry::load(&path).unwrap();
    let lifecycle = spiteroom_ios_bridge::Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let request = lifecycle.request().unwrap();
    registry
        .prepare(&path, vec![source("three.arw", b"new grant", "hash3")])
        .unwrap();
    lifecycle.cancel();
    assert!(!request.complete((), |_| Registry::commit(&path).unwrap()));
    assert_eq!(Registry::load(&path).unwrap().len(), 2);
}

#[test]
fn rebind_keeps_previous_verified_grant_as_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("FilesLibrary.json");
    let original = source("original.arw", b"initial grant", "hash1");
    let other = source("second.arw", b"second grant", "hash1");
    let registry = Registry::load(&path).unwrap();
    registry
        .prepare(&path, vec![original.clone(), other.clone()])
        .unwrap();
    Registry::commit(&path).unwrap();
    let registry = Registry::load(&path).unwrap();
    let bindings = registry.candidates("hash1");
    assert!(bindings == vec![other.clone(), original.clone()]);
    registry.prepare(&path, vec![other.clone()]).unwrap();
    Registry::commit(&path).unwrap();
    let registry = Registry::load(&path).unwrap();
    assert_eq!(registry.len(), 1);
    assert!(registry.candidates("hash1") == vec![other, original]);
}

#[test]
fn managed_binding_preferred_over_newer_external_grant() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("FilesLibrary.json");
    let local = PhotoSource::managed("Originals/hash/local.arw".into(), "hash".into());
    let registry = Registry::default()
        .prepare(&path, vec![local.clone()])
        .unwrap();
    Registry::commit(&path).unwrap();
    registry
        .prepare(&path, vec![source("card.arw", b"external", "hash")])
        .unwrap();
    Registry::commit(&path).unwrap();
    let registry = Registry::load(&path).unwrap();
    assert!(registry.candidates("hash")[0] == local);
    assert_eq!(registry.preferred_name("hash"), Some("local.arw"));
}
