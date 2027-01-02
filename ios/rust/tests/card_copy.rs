#[path = "../src/card_copy.rs"]
mod card_copy;

use card_copy::{
    copy_bytes_to_library as copy_to_library, managed_path, recover_bytes as recover_published,
    ORIGINALS,
};
use rpe_catalog::{file_ops::PendingFile, import::hash_file};
use std::{cell::Cell, fs};

#[test]
fn copy_is_verified_and_retry_reuses_original_after_card_removal() {
    let root = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let path = card.path().join("IMG_1001.ARW");
    fs::write(&path, b"photo bytes").unwrap();
    let hash = hash_file(&path).unwrap();
    let destination = copy_to_library(root.path(), &path, &hash, || false).unwrap();
    assert_eq!(destination.file_name(), path.file_name());
    assert_eq!(
        fs::read(root.path().join(&destination)).unwrap(),
        b"photo bytes"
    );
    assert_eq!(fs::read(&path).unwrap(), b"photo bytes");
    let renamed = card.path().join("renamed.ARW");
    fs::rename(path, &renamed).unwrap();
    assert_eq!(
        copy_to_library(root.path(), &renamed, &hash, || false).unwrap(),
        destination
    );
    drop(card);
    assert_eq!(hash_file(&root.path().join(destination)).unwrap(), hash);
}

#[test]
fn cancellation_removes_staging_and_retry_recovers_crash_partial() {
    let root = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let path = card.path().join("IMG_1001.ARW");
    fs::write(&path, vec![7; 3 << 20]).unwrap();
    let hash = hash_file(&path).unwrap();
    let calls = Cell::new(0);
    assert!(copy_to_library(root.path(), &path, &hash, || {
        calls.set(calls.get() + 1);
        calls.get() >= 3
    })
    .is_err());
    let directory = root.path().join(ORIGINALS).join(&hash);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    let partial = PendingFile::create(&directory).unwrap();
    fs::write(partial.path(), b"incomplete").unwrap();
    std::mem::forget(partial);
    let copied = copy_to_library(root.path(), &path, &hash, || false).unwrap();
    assert_eq!(fs::read_dir(directory).unwrap().count(), 2);
    assert_eq!(hash_file(&root.path().join(copied)).unwrap(), hash);
}

#[test]
fn changed_source_and_corrupt_destination_never_overwrite_existing_bytes() {
    let root = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let path = card.path().join("IMG_1001.ARW");
    fs::write(&path, b"original bytes").unwrap();
    let hash = hash_file(&path).unwrap();
    fs::write(&path, b"changed card file").unwrap();
    assert!(copy_to_library(root.path(), &path, &hash, || false).is_err());
    fs::write(&path, b"original bytes").unwrap();
    let destination = root
        .path()
        .join(ORIGINALS)
        .join(&hash)
        .join(path.file_name().unwrap());
    fs::write(&destination, b"other bytes").unwrap();
    let copied = copy_to_library(root.path(), &path, &hash, || false).unwrap();
    assert_ne!(root.path().join(&copied), destination);
    assert_eq!(fs::read(destination).unwrap(), b"other bytes");
    assert_eq!(hash_file(&root.path().join(copied)).unwrap(), hash);
}

#[test]
fn locator_survives_container_move_and_rejects_unsafe_paths() {
    let container = tempfile::tempdir().unwrap();
    let root = container.path().join("old-container");
    fs::create_dir(&root).unwrap();
    let card = tempfile::tempdir().unwrap();
    let source = card.path().join("original.ARW");
    fs::write(&source, b"original bytes").unwrap();
    let hash = hash_file(&source).unwrap();
    let relative = copy_to_library(&root, &source, &hash, || false).unwrap();
    let current_root = container.path().join("new-container");
    fs::rename(root, &current_root).unwrap();
    let path = managed_path(&current_root, &relative, &hash).unwrap();
    assert_eq!(hash_file(&path).unwrap(), hash);
    assert!(managed_path(&current_root, &source, &hash).is_err());
    assert!(managed_path(&current_root, &relative.join("extra"), &hash).is_err());
    assert!(managed_path(&current_root, &relative, "wrong").is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&source, &path).unwrap();
        assert!(managed_path(&current_root, &relative, &hash).is_err());
    }
}

#[test]
fn startup_recovers_only_unregistered_verified_files_and_cleans_partials() {
    let root = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let one = card.path().join("one.dng");
    let two = card.path().join("two.dng");
    fs::write(&one, b"first photo").unwrap();
    fs::write(&two, b"second photo").unwrap();
    let hash_one = hash_file(&one).unwrap();
    let hash_two = hash_file(&two).unwrap();
    let registered = copy_to_library(root.path(), &one, &hash_one, || false).unwrap();
    let orphan = copy_to_library(root.path(), &two, &hash_two, || false).unwrap();
    let staging = PendingFile::create(&root.path().join(ORIGINALS).join(&hash_two)).unwrap();
    fs::write(staging.path(), b"partial").unwrap();
    std::mem::forget(staging);
    // Deliberately damage a registered copy. Recovery must skip it; opening
    // an existing catalog asset is responsible for its content check.
    fs::write(root.path().join(&registered), b"changed registered photo").unwrap();
    drop(card);
    let recovered = recover_published(
        root.path(),
        |hash, path| hash == hash_one && path == registered,
        || false,
    )
    .unwrap();
    assert_eq!(recovered, vec![(hash_two.clone(), orphan)]);
    assert_eq!(
        fs::read_dir(root.path().join(ORIGINALS).join(hash_two))
            .unwrap()
            .count(),
        2
    );
}

#[test]
fn completed_copy_without_registry_binding_is_not_recovered() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("source.dng");
    fs::write(&original, b"completed photo").unwrap();
    let hash = hash_file(&original).unwrap();
    let relative = copy_to_library(root.path(), &original, &hash, || false).unwrap();
    card_copy::finish_import(root.path(), &hash).unwrap();
    let staging = PendingFile::create(&root.path().join(ORIGINALS).join(&hash)).unwrap();
    let partial = staging.path().to_owned();
    fs::write(&partial, b"partial").unwrap();
    std::mem::forget(staging);
    assert!(recover_published(root.path(), |_, _| false, || false)
        .unwrap()
        .is_empty());
    assert_eq!(hash_file(&root.path().join(relative)).unwrap(), hash);
    assert!(!partial.exists());
}
