//! Real-file lifecycle checks: missing files, exclusive creation, state and backups.
use rpe_catalog::{
    list_backups, management::*, prune_backups, restore_backup, BackupReason, Catalog,
};

#[test]
fn open_existing_does_not_create_and_new_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photos.rpedb");
    assert!(open_existing(&path).is_err());
    assert!(!path.exists());
    let (catalog, _) = create_catalog(&path).unwrap();
    save_library_state(&catalog, "my library").unwrap();
    assert!(create_catalog(&path).is_err());
    drop(catalog);
    let (catalog, _) = open_existing(&path).unwrap();
    assert_eq!(
        load_library_state(&catalog).unwrap().as_deref(),
        Some("my library")
    );
}

#[test]
fn state_follows_the_database_and_its_backups() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    assert_eq!(load_library_state(&catalog).unwrap(), None);
    save_library_state(&catalog, "first").unwrap();
    save_library_state(&catalog, "second").unwrap();
    let backup = catalog.backup(BackupReason::Manual).unwrap();
    drop(catalog);
    let moved = dir.path().join("moved.rpedb");
    std::fs::rename(&path, &moved).unwrap();
    let (catalog, _) = open_existing(&moved).unwrap();
    assert_eq!(
        load_library_state(&catalog).unwrap().as_deref(),
        Some("second")
    );
    let (backed_up, _) = open_existing(&backup.path).unwrap();
    assert_eq!(
        load_library_state(&backed_up).unwrap().as_deref(),
        Some("second")
    );
}

#[test]
fn backup_ownership_and_retention_are_isolated_in_a_shared_directory() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let b = dir.path().join("b.rpedb");
    let ca = Catalog::open(&a).unwrap();
    let cb = Catalog::open(&b).unwrap();
    for _ in 0..12 {
        ca.backup(BackupReason::Manual).unwrap();
    }
    let retained = cb.backup(BackupReason::Manual).unwrap();
    assert!(list_backups(&a).unwrap().iter().all(|i| i
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("a-")));
    prune_backups(&a).unwrap();
    assert!(retained.path.exists());
    assert_eq!(list_backups(&a).unwrap().len(), 10);
    assert_eq!(list_backups(&b).unwrap().len(), 2);
    // Equal stems with different extensions cannot claim each other's backups.
    let other = Catalog::open(dir.path().join("a.sqlite")).unwrap();
    let isolated = other.backup(BackupReason::Manual).unwrap();
    assert!(!list_backups(&a)
        .unwrap()
        .iter()
        .any(|i| i.path == isolated.path));
}

#[test]
fn restore_validates_before_replacement_and_preserves_the_previous_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    save_library_state(&catalog, "before").unwrap();
    let backup = catalog.backup(BackupReason::Manual).unwrap();
    save_library_state(&catalog, "after").unwrap();
    drop(catalog);
    let invalid = dir.path().join("invalid.rpedb");
    std::fs::write(&invalid, b"not sqlite").unwrap();
    assert!(restore_backup(&path, &invalid).is_err());
    let (catalog, _) = open_existing(&path).unwrap();
    assert_eq!(
        load_library_state(&catalog).unwrap().as_deref(),
        Some("after")
    );
    drop(catalog);
    let aside = restore_backup(&path, &backup.path).unwrap();
    let (restored, _) = open_existing(&path).unwrap();
    let (preserved, _) = open_existing(&aside).unwrap();
    assert_eq!(
        load_library_state(&restored).unwrap().as_deref(),
        Some("before")
    );
    assert_eq!(
        load_library_state(&preserved).unwrap().as_deref(),
        Some("after")
    );
}

#[test]
fn rejected_destination_does_not_migrate_or_create_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.rpedb");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA user_version=999; CREATE TABLE assets (id INTEGER);")
        .unwrap();
    drop(conn);
    assert!(open_existing(&path)
        .err()
        .unwrap()
        .to_string()
        .contains("newer"));
    assert!(list_backups(&path).unwrap().is_empty());
    let empty = dir.path().join("empty.rpedb");
    std::fs::write(&empty, b"").unwrap();
    assert!(open_existing(&empty).is_err());
}
