//! Real-filesystem tests for the no-overwrite primitives.
use rpe_catalog::file_ops::{
    is_partial_name, remove_if_same, rename_noreplace, CheckDepth, FileIdentity, IdentityMatch,
    OnCollision, PendingFile, Publication, PublishError, PublishedFile, Recheck, Removal,
    RenameError,
};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Read},
    path::Path,
    sync::Barrier,
    time::{Duration, UNIX_EPOCH},
};

fn names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn created(publication: Publication) -> PublishedFile {
    match publication {
        Publication::Created(file) => file,
        Publication::Existing(path) => panic!("reused {}", path.display()),
    }
}

fn pending(dir: &Path, bytes: &[u8]) -> PendingFile {
    let mut file = PendingFile::create(dir).unwrap();
    file.copy_from(bytes, None).unwrap();
    file
}

// ---- rename_noreplace ----

#[test]
fn rename_moves_the_file_and_keeps_its_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("a.arw"), dir.path().join("b.arw"));
    fs::write(&src, b"photo").unwrap();
    let identity = FileIdentity::read_with_hash(&src).unwrap();
    rename_noreplace(&src, &dst).unwrap();
    assert_eq!(names(dir.path()), BTreeSet::from(["b.arw".to_string()]));
    assert!(identity
        .recheck(&dst, CheckDepth::Content)
        .unwrap()
        .is_same());
    assert_eq!(
        identity.recheck(&src, CheckDepth::Quick).unwrap(),
        Recheck::Missing
    );
}

#[test]
fn rename_refuses_any_existing_destination() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.arw");
    fs::write(&src, b"photo").unwrap();
    fs::write(dir.path().join("taken.arw"), b"other").unwrap();
    fs::create_dir(dir.path().join("folder.arw")).unwrap();
    fs::hard_link(&src, dir.path().join("link.arw")).unwrap();
    for name in ["taken.arw", "folder.arw", "link.arw"] {
        let error = rename_noreplace(&src, &dir.path().join(name)).unwrap_err();
        assert!(
            matches!(error, RenameError::DestinationExists { .. }),
            "{name}: {error:?}"
        );
    }
    assert_eq!(fs::read(&src).unwrap(), b"photo");
    assert_eq!(fs::read(dir.path().join("taken.arw")).unwrap(), b"other");
    assert_eq!(names(dir.path()).len(), 4);
}

#[test]
fn rename_reports_a_missing_source_or_folder() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.arw");
    for dst in [src.clone(), dir.path().join("b.arw")] {
        let error = rename_noreplace(&src, &dst).unwrap_err();
        assert!(
            matches!(error, RenameError::SourceMissing { .. }),
            "{error:?}"
        );
    }
    fs::write(&src, b"photo").unwrap();
    let error = rename_noreplace(&src, &dir.path().join("none").join("b.arw")).unwrap_err();
    assert!(matches!(error, RenameError::Io { .. }), "{error:?}");
    rename_noreplace(&src, &src).unwrap();
    assert_eq!(fs::read(&src).unwrap(), b"photo");
}

#[test]
fn rename_supports_case_only_changes_long_and_non_ascii_names() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("{}.ARW", "x".repeat(240));
    let mut src = dir.path().join("img_1.arw");
    fs::write(&src, b"photo").unwrap();
    for name in [
        "IMG_1.ARW",
        "Übung 写真 🌅.ARW",
        "übung 写真 🌅.ARW",
        "ΟΔΟΣ.arw",
        "οδος.arw",
        &long,
    ] {
        let dst = dir.path().join(name);
        rename_noreplace(&src, &dst).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(names(dir.path()), BTreeSet::from([name.to_string()]));
        src = dst;
    }
    assert_eq!(fs::read(&src).unwrap(), b"photo");
}

#[test]
fn rename_works_beyond_the_classic_windows_path_limit() {
    let dir = tempfile::tempdir().unwrap();
    let deep = dir.path().join("d".repeat(120)).join("e".repeat(120));
    fs::create_dir_all(&deep).unwrap();
    let (src, dst) = (deep.join("photo one.arw"), deep.join("photo two.arw"));
    fs::write(&src, b"photo").unwrap();
    rename_noreplace(&src, &dst).unwrap();
    assert!(FileIdentity::read_with_hash(&dst).is_ok());
}

#[test]
fn rename_moves_a_read_only_file_without_changing_it() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("a.arw"), dir.path().join("b.arw"));
    fs::write(&src, b"photo").unwrap();
    let writable = fs::metadata(&src).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&src, read_only).unwrap();
    rename_noreplace(&src, &dst).unwrap();
    assert!(fs::metadata(&dst).unwrap().permissions().readonly());
    fs::set_permissions(&dst, writable).unwrap();
}

#[test]
fn a_file_created_at_the_last_moment_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    for round in 0..200 {
        let src = dir.path().join(format!("src-{round}"));
        let dst = dir.path().join(format!("dst-{round}"));
        fs::write(&src, b"photo").unwrap();
        let barrier = Barrier::new(2);
        let (renamed, other) = std::thread::scope(|scope| {
            let rename = scope.spawn(|| {
                barrier.wait();
                rename_noreplace(&src, &dst)
            });
            let create = scope.spawn(|| {
                barrier.wait();
                OpenOptions::new().write(true).create_new(true).open(&dst)
            });
            (rename.join().unwrap(), create.join().unwrap())
        });
        assert_ne!(renamed.is_ok(), other.is_ok(), "round {round}: one winner");
        let expected: &[u8] = if renamed.is_ok() { b"photo" } else { b"" };
        assert_eq!(fs::read(&dst).unwrap(), expected);
        assert_eq!(src.exists(), renamed.is_err());
    }
}

#[test]
fn of_many_renames_to_one_name_exactly_one_wins() {
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("photo.arw");
    let barrier = Barrier::new(8);
    let wins: usize = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8u8)
            .map(|i| {
                let (dir, dst, barrier) = (dir.path(), &dst, &barrier);
                scope.spawn(move || {
                    let src = dir.join(format!("src-{i}"));
                    fs::write(&src, [i]).unwrap();
                    barrier.wait();
                    usize::from(rename_noreplace(&src, dst).is_ok())
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).sum()
    });
    assert_eq!(wins, 1);
    let contents: BTreeSet<Vec<u8>> = names(dir.path())
        .iter()
        .map(|n| fs::read(dir.path().join(n)).unwrap())
        .collect();
    assert_eq!(contents, (0..8u8).map(|i| vec![i]).collect());
}

#[cfg(windows)]
#[test]
fn an_exclusively_opened_file_is_in_use_but_can_be_identified() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("a.arw"), dir.path().join("b.arw"));
    fs::write(&src, b"photo").unwrap();
    let identity = FileIdentity::read_with_hash(&src).unwrap();
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&src)
        .unwrap();
    let error = rename_noreplace(&src, &dst).unwrap_err();
    assert!(matches!(error, RenameError::InUse { .. }), "{error:?}");
    assert!(identity.recheck(&src, CheckDepth::Quick).unwrap().is_same());
    assert!(identity.recheck(&src, CheckDepth::Content).is_err());
    assert!(remove_if_same(&src, &identity).is_err());
    drop(lock);
    rename_noreplace(&src, &dst).unwrap();
}

#[cfg(windows)]
#[test]
fn names_that_windows_would_silently_change_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.arw");
    fs::write(&src, b"photo").unwrap();
    for name in ["b.", "b ", "b.arw:stream", "NUL", ".."] {
        let error = rename_noreplace(&src, &dir.path().join(name)).unwrap_err();
        assert!(
            matches!(
                error,
                RenameError::Io { .. } | RenameError::DestinationExists { .. }
            ),
            "{name}: {error:?}"
        );
        assert_eq!(names(dir.path()), BTreeSet::from(["a.arw".to_string()]));
    }
}

// ---- FileIdentity ----

#[test]
fn identity_survives_serialization_and_spots_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.arw");
    fs::write(&path, b"photo").unwrap();
    let recorded = FileIdentity::read_with_hash(&path).unwrap();
    let json = serde_json::to_string(&recorded).unwrap();
    let restored: FileIdentity = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, recorded);
    assert!(restored
        .recheck(&path, CheckDepth::Quick)
        .unwrap()
        .is_same());

    // Keep the old file alive so its id cannot be reused.
    fs::rename(&path, dir.path().join("aside")).unwrap();
    fs::write(&path, b"new contents").unwrap();
    for depth in [CheckDepth::Quick, CheckDepth::Content] {
        assert_eq!(
            restored.recheck(&path, depth).unwrap(),
            Recheck::Present(IdentityMatch::Different)
        );
    }
}

#[test]
fn a_content_check_without_a_recorded_hash_is_uncertain() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.arw");
    fs::write(&path, b"photo").unwrap();
    let recorded = FileIdentity::read(&path).unwrap();
    let uncertain = Recheck::Present(IdentityMatch::Uncertain);
    assert_eq!(
        recorded.recheck(&path, CheckDepth::Content).unwrap(),
        uncertain
    );
    assert_eq!(
        remove_if_same(&path, &recorded).unwrap(),
        Removal::Kept(uncertain)
    );
    assert!(path.exists());
}

#[test]
fn an_absent_folder_is_unreachable_and_a_folder_is_not_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("card");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("a.arw");
    fs::write(&path, b"photo").unwrap();
    let recorded = FileIdentity::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        recorded.recheck(&path, CheckDepth::Quick).unwrap(),
        Recheck::Present(IdentityMatch::Different)
    );
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(
        recorded.recheck(&path, CheckDepth::Quick).unwrap(),
        Recheck::Unreachable
    );
}

// ---- PendingFile ----

#[test]
fn publishing_writes_the_bytes_date_and_identity() {
    let dir = tempfile::tempdir().unwrap();
    let date = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let mut file = PendingFile::create(dir.path()).unwrap();
    assert!(is_partial_name(file.path().file_name().unwrap()));
    file.copy_from(&b"photo"[..], Some(date)).unwrap();
    let published = created(
        file.publish(OsStr::new("a.arw"), OnCollision::Suffix)
            .unwrap(),
    );
    let (path, identity) = published.keep();
    assert_eq!(names(dir.path()), BTreeSet::from(["a.arw".to_string()]));
    assert_eq!(fs::read(&path).unwrap(), b"photo");
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), date);
    assert_eq!(identity.size(), 5);
    assert!(identity
        .recheck(&path, CheckDepth::Content)
        .unwrap()
        .is_same());
}

#[test]
fn an_encoder_can_write_through_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let file = PendingFile::create(dir.path()).unwrap();
    fs::write(file.path(), b"dng").unwrap();
    let (path, _) = created(
        file.publish(OsStr::new("a.dng"), OnCollision::Suffix)
            .unwrap(),
    )
    .keep();
    assert_eq!(fs::read(path).unwrap(), b"dng");
}

#[test]
fn racing_publishers_of_one_name_all_keep_their_own_bytes() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("photo.arw"), b"already here").unwrap();
    let barrier = Barrier::new(8);
    std::thread::scope(|scope| {
        for i in 0..8u8 {
            let (dir, barrier) = (dir.path(), &barrier);
            scope.spawn(move || {
                let file = pending(dir, &[i; 32]);
                barrier.wait();
                let (path, _) = created(
                    file.publish(OsStr::new("photo.arw"), OnCollision::ReuseIdentical)
                        .unwrap(),
                )
                .keep();
                assert_eq!(fs::read(path).unwrap(), [i; 32]);
            });
        }
    });
    assert_eq!(
        fs::read(dir.path().join("photo.arw")).unwrap(),
        b"already here"
    );
    let expected: BTreeSet<String> = (1..=8)
        .map(|n| format!("photo-{n}.arw"))
        .chain(["photo.arw".to_string()])
        .collect();
    assert_eq!(names(dir.path()), expected);
}

#[test]
fn an_identical_file_is_reused_only_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("a.arw");
    fs::write(&taken, b"photo").unwrap();
    let reused = pending(dir.path(), b"photo")
        .publish(OsStr::new("a.arw"), OnCollision::ReuseIdentical)
        .unwrap();
    assert!(matches!(reused, Publication::Existing(path) if path == taken));
    assert_eq!(names(dir.path()).len(), 1);

    let copy = created(
        pending(dir.path(), b"photo")
            .publish(OsStr::new("a.arw"), OnCollision::Suffix)
            .unwrap(),
    );
    assert_eq!(copy.path(), dir.path().join("a-1.arw"));
    assert_eq!(copy.discard().unwrap(), Removal::Removed);
    assert_eq!(fs::read(&taken).unwrap(), b"photo");
}

#[test]
fn failures_and_cancellation_leave_only_other_peoples_files() {
    struct Fails(usize);
    impl Read for Fails {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::other("cancelled"));
            }
            self.0 -= 1;
            buffer[0] = 1;
            Ok(1)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.arw"), b"theirs").unwrap();

    let mut file = PendingFile::create(dir.path()).unwrap();
    let error = file.copy_from(Fails(3), None).unwrap_err();
    assert!(error.to_string().contains("cancelled"), "{error}");
    drop(file);

    let mut file = PendingFile::create(dir.path()).unwrap();
    file.expect_sha256("not the hash");
    let error = file.copy_from(&b"changed source"[..], None).unwrap_err();
    assert!(matches!(error, PublishError::VerificationFailed { .. }));
    drop(file);

    // The disk returns other bytes than were written.
    let file = pending(dir.path(), b"photo");
    fs::write(file.path(), b"rot!!").unwrap();
    let error = file
        .publish(OsStr::new("a.arw"), OnCollision::Suffix)
        .unwrap_err();
    assert!(matches!(error, PublishError::VerificationFailed { .. }));

    for name in ["", "..", "sub/a.arw"] {
        assert!(pending(dir.path(), b"photo")
            .publish(OsStr::new(name), OnCollision::Suffix)
            .is_err());
    }
    let too_long = "x".repeat(400);
    assert!(pending(dir.path(), b"photo")
        .publish(OsStr::new(&too_long), OnCollision::Suffix)
        .is_err());
    assert!(PendingFile::create(&dir.path().join("none")).is_err());

    assert_eq!(names(dir.path()), BTreeSet::from(["a.arw".to_string()]));
    assert_eq!(fs::read(dir.path().join("a.arw")).unwrap(), b"theirs");
}

#[test]
fn dropping_a_published_file_removes_it_but_never_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let publish = || {
        created(
            pending(dir.path(), b"photo")
                .publish(OsStr::new("a.arw"), OnCollision::Suffix)
                .unwrap(),
        )
    };
    drop(publish());
    assert!(names(dir.path()).is_empty());

    let published = publish();
    let path = published.path().to_path_buf();
    assert!(published.identity().sha256().is_some());
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"replacement").unwrap();
    drop(published);
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
}
