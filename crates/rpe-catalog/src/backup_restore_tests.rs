use super::*;

#[test]
fn backup_age_uses_local_filename_time_and_never_goes_negative() {
    let now = chrono::Local::now().naive_local();
    let mut backup = BackupInfo {
        path: "example.rpedb".into(),
        reason: BackupReason::Manual,
        created_at: now + chrono::Duration::days(1),
    };
    assert_eq!(backup.age_seconds(), 0);
    backup.created_at = now - chrono::Duration::hours(1);
    assert!(backup.age_seconds() >= 3600);
}

#[test]
fn late_replacement_failure_rolls_back_the_database_and_both_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current.rpedb");
    let aside = dir.path().join("preserved.rpedb");
    let staged = dir.path().join("missing.rpedb");
    std::fs::write(&path, b"original").unwrap();
    for suffix in ["-wal", "-shm"] {
        std::fs::write(sidecar_path(&path, suffix), suffix).unwrap();
    }
    assert!(replace_files(&path, &staged, &aside).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert!(!aside.exists());
    for suffix in ["-wal", "-shm"] {
        assert_eq!(
            std::fs::read(sidecar_path(&path, suffix)).unwrap(),
            suffix.as_bytes()
        );
        assert!(!sidecar_path(&aside, suffix).exists());
    }
}

#[test]
fn partial_sidecar_failure_returns_the_original_database_to_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current.rpedb");
    let aside = dir.path().join("preserved.rpedb");
    let staged = dir.path().join("staged.rpedb");
    std::fs::write(&path, b"original").unwrap();
    std::fs::write(&staged, b"restored").unwrap();
    std::fs::write(sidecar_path(&path, "-wal"), b"wal").unwrap();
    // A nonempty directory makes a file rename fail on every supported OS.
    let obstacle = sidecar_path(&aside, "-wal");
    std::fs::create_dir(&obstacle).unwrap();
    std::fs::write(obstacle.join("keep"), b"x").unwrap();
    assert!(replace_files(&path, &staged, &aside).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert_eq!(std::fs::read(sidecar_path(&path, "-wal")).unwrap(), b"wal");
}
