//! Publishing on a filesystem without exclusive renames, simulated by the
//! rename step.
use super::*;
use std::{collections::BTreeMap, fs, io::Write, sync::Barrier, time::Duration};

fn unsupported(src: &Path, _: &Path) -> Result<(), RenameError> {
    Err(RenameError::Unsupported {
        path: src.into(),
        source: io::ErrorKind::Unsupported.into(),
    })
}

fn publish(
    dir: &Path,
    bytes: &[u8],
    on_collision: OnCollision,
    copy: CopyStep,
) -> Result<Publication, PublishError> {
    let mut file = PendingFile::create(dir).unwrap();
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    file.copy_from(bytes, Some(date)).unwrap();
    let steps = Steps {
        rename: &unsupported,
        copy,
        cancelled: &|| false,
    };
    file.publish_with(OsStr::new("a.arw"), on_collision, &steps)
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect()
}

fn expected<const N: usize>(files: [(&str, &[u8]); N]) -> BTreeMap<String, Vec<u8>> {
    files.map(|(n, b)| (n.to_owned(), b.to_vec())).into()
}

#[test]
fn the_fallback_publishes_verified_bytes_and_the_date() {
    let dir = tempfile::tempdir().unwrap();
    let result = publish(dir.path(), b"photo", OnCollision::Suffix, &copy_contents).unwrap();
    let Publication::Created(file) = result else {
        panic!("{result:?}")
    };
    let (path, identity) = file.keep();
    assert_eq!(files(dir.path()), expected([("a.arw", b"photo")]));
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
    );
    // The identity describes the final file, not the deleted private one.
    assert_eq!(identity, FileIdentity::read_with_hash(&path).unwrap());
}

#[test]
fn the_fallback_keeps_the_collision_rules() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.arw"), b"photo").unwrap();
    let reused = publish(
        dir.path(),
        b"photo",
        OnCollision::ReuseIdentical,
        &copy_contents,
    );
    assert!(matches!(reused.unwrap(), Publication::Existing(_)));
    assert_eq!(files(dir.path()).len(), 1);
    match publish(dir.path(), b"photo", OnCollision::Suffix, &copy_contents).unwrap() {
        Publication::Created(file) => drop(file.keep()),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        files(dir.path()),
        expected([("a.arw", b"photo"), ("a-1.arw", b"photo")])
    );
}

#[test]
fn racing_fallbacks_each_get_their_own_name() {
    let dir = tempfile::tempdir().unwrap();
    // Both publishers hold a claim before either copies.
    let claimed = Barrier::new(2);
    std::thread::scope(|scope| {
        for bytes in [b"one", b"two"] {
            let (dir, claimed) = (dir.path(), &claimed);
            scope.spawn(move || {
                let copy = |private: &Path, file: &mut File| {
                    claimed.wait();
                    copy_contents(private, file)
                };
                match publish(dir, bytes, OnCollision::ReuseIdentical, &copy).unwrap() {
                    Publication::Created(file) => {
                        let (path, _) = file.keep();
                        assert_eq!(fs::read(path).unwrap(), bytes);
                    }
                    other => panic!("{other:?}"),
                }
            });
        }
    });
    let found = files(dir.path());
    assert_eq!(
        found.keys().collect::<Vec<_>>(),
        ["a-1.arw", "a.arw"],
        "{found:?}"
    );
}

#[test]
fn a_failure_after_the_claim_leaves_only_the_neighbour() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.arw"), b"theirs").unwrap();

    let disk_full = |_: &Path, file: &mut File| {
        file.write_all(b"pho")?;
        Err(io::ErrorKind::StorageFull.into())
    };
    let error = publish(dir.path(), b"photo", OnCollision::Suffix, &disk_full).unwrap_err();
    assert!(
        matches!(&error, PublishError::Io { path, source }
            if path.ends_with("a-1.arw") && source.kind() == io::ErrorKind::StorageFull),
        "{error:?}"
    );
    assert_eq!(files(dir.path()), expected([("a.arw", b"theirs")]));

    let corrupts = |_: &Path, file: &mut File| file.write_all(b"wrong");
    let error = publish(dir.path(), b"photo", OnCollision::Suffix, &corrupts).unwrap_err();
    assert!(
        matches!(error, PublishError::VerificationFailed { .. }),
        "{error:?}"
    );
    assert_eq!(files(dir.path()), expected([("a.arw", b"theirs")]));
}

#[test]
fn a_file_that_replaced_the_claim_is_kept_and_not_reported_as_published() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.arw");
    // Even identical bytes are someone else's file.
    for (theirs, fails) in [(b"other", true), (b"photo", false)] {
        let replaced = |private: &Path, file: &mut File| {
            copy_contents(private, file)?;
            fs::rename(&path, dir.path().join("moved aside"))?;
            fs::write(&path, theirs)?;
            if fails {
                return Err(io::Error::other("copy failed"));
            }
            Ok(())
        };
        assert!(publish(dir.path(), b"photo", OnCollision::Suffix, &replaced).is_err());
        assert_eq!(
            files(dir.path()),
            expected([("a.arw", theirs), ("moved aside", b"photo")])
        );
        fs::remove_file(&path).unwrap();
        fs::remove_file(dir.path().join("moved aside")).unwrap();
    }
}

#[test]
fn cancellation_during_verification_cleans_only_private_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut pending = PendingFile::create(dir.path()).unwrap();
    pending.copy_from(&vec![7u8; 3 << 20][..], None).unwrap();
    fs::write(dir.path().join("existing.arw"), b"keep").unwrap();
    let calls = std::cell::Cell::new(0);
    let result = pending.publish_until(OsStr::new("photo.arw"), OnCollision::Suffix, || {
        calls.set(calls.get() + 1);
        calls.get() > 1
    });
    assert!(
        matches!(result, Err(PublishError::Io { source, .. }) if source.kind() == io::ErrorKind::Interrupted)
    );
    assert_eq!(files(dir.path()), expected([("existing.arw", b"keep")]));
}

#[test]
fn atomic_publication_refuses_fallback_without_claiming_any_original_name() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.arw"), b"neighbour").unwrap();
    let mut pending = PendingFile::create_atomic(dir.path()).unwrap();
    pending.copy_from(&b"photo"[..], None).unwrap();
    let steps = Steps {
        rename: &unsupported,
        copy: &|_, _| panic!("atomic publication must never claim final file"),
        cancelled: &|| false,
    };
    let result = pending.publish_with(OsStr::new("a.arw"), OnCollision::Suffix, &steps);
    assert!(matches!(
        result,
        Err(PublishError::Rename(RenameError::Unsupported { .. }))
    ));
    assert_eq!(files(dir.path()), expected([("a.arw", b"neighbour")]));
}

#[test]
fn atomic_staging_never_truncates_or_removes_a_replaced_private_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut pending = PendingFile::create_atomic(dir.path()).unwrap();
    let path = pending.path().to_owned();
    fs::rename(&path, dir.path().join("moved aside")).unwrap();
    fs::write(&path, b"someone else's file").unwrap();
    assert!(pending.copy_from(&b"photo"[..], None).is_err());
    drop(pending);
    assert_eq!(fs::read(&path).unwrap(), b"someone else's file");
    assert_eq!(fs::read(dir.path().join("moved aside")).unwrap(), b"");
}

#[test]
fn atomic_publication_refuses_replaced_private_path_even_with_identical_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut pending = PendingFile::create_atomic(dir.path()).unwrap();
    pending.copy_from(&b"photo"[..], None).unwrap();
    let path = pending.path().to_owned();
    fs::rename(&path, dir.path().join("moved aside")).unwrap();
    fs::write(&path, b"photo").unwrap();
    assert!(pending
        .publish(OsStr::new("photo.arw"), OnCollision::Suffix)
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"photo");
    assert!(!dir.path().join("photo.arw").exists());
}

#[test]
fn atomic_publication_keeps_collision_and_cancellation_rules() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("photo.arw"), b"neighbour").unwrap();
    let mut pending = PendingFile::create_atomic(dir.path()).unwrap();
    pending.copy_from(&b"photo"[..], None).unwrap();
    let result = pending
        .publish_until(OsStr::new("photo.arw"), OnCollision::Suffix, || false)
        .unwrap();
    let Publication::Created(file) = result else {
        panic!("expected a copy")
    };
    assert_eq!(file.keep().0, dir.path().join("photo-1.arw"));
    let mut pending = PendingFile::create_atomic(dir.path()).unwrap();
    pending.copy_from(&b"photo"[..], None).unwrap();
    assert!(pending
        .publish_until(OsStr::new("photo.arw"), OnCollision::Suffix, || true)
        .is_err());
    assert_eq!(
        files(dir.path()),
        expected([("photo.arw", b"neighbour"), ("photo-1.arw", b"photo")])
    );
}
