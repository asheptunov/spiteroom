#[path = "../src/file_registry.rs"]
mod file_registry;

use file_registry::{Grant, PhotoSource, Registry};

fn source(name: &str, bookmark: &[u8], hash: &str) -> PhotoSource {
    PhotoSource {
        grant: Grant {
            name: name.into(),
            bookmark: bookmark.to_vec(),
            folder: false,
        },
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
