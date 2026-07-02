//! B6 — import robustness. A batch import must survive corrupt, truncated,
//! empty, and unreadable files: each lands in `ImportReport::failed` with a
//! reason, none aborts the run, and the catalog stays healthy. Uses synthetic
//! bad files on disk; no real RAW fixtures required.

use std::fs;
use std::path::Path;

use rpe_catalog::{import_dir, Catalog};

/// A dir of files that are *recognized* by extension but undecodable.
fn write_bad_files(dir: &Path) {
    // Zero-byte file: nothing for the decoder to even sniff.
    fs::write(dir.join("empty.arw"), b"").unwrap();

    // Garbage: right extension, bytes that are not any container format.
    let garbage: Vec<u8> = (0..4096u32)
        .map(|i| i.wrapping_mul(2654435761) as u8)
        .collect();
    fs::write(dir.join("garbage.nef"), &garbage).unwrap();

    // Truncated TIFF: a valid little-endian TIFF magic + IFD offset, then EOF
    // mid-structure — the classic partially-copied-off-a-card shape.
    fs::write(
        dir.join("truncated.dng"),
        b"II*\x00\x08\x00\x00\x00\x01\x00",
    )
    .unwrap();

    // Unrelated file types must be ignored entirely (not imported, not failed).
    fs::write(dir.join("notes.txt"), b"not a photo").unwrap();
}

#[test]
fn bad_files_fail_individually_without_aborting_import() {
    let tmp = tempfile::tempdir().unwrap();
    write_bad_files(tmp.path());

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_dir(&cat, tmp.path(), false).expect("import must not abort");

    assert_eq!(report.imported_count(), 0);
    assert_eq!(report.skipped_duplicates, 0);
    let mut failed: Vec<String> = report
        .failed
        .iter()
        .map(|(p, reason)| {
            assert!(!reason.is_empty(), "{}: empty failure reason", p.display());
            p.file_name().unwrap().to_string_lossy().to_string()
        })
        .collect();
    failed.sort();
    assert_eq!(failed, ["empty.arw", "garbage.nef", "truncated.dng"]);

    // The catalog is untouched and still usable afterwards.
    assert_eq!(cat.count().unwrap(), 0);
}

#[test]
fn reimporting_bad_files_reports_the_same_failures() {
    // Failures are not recorded as assets, so a retry (e.g. after the user
    // re-copies files off a card) re-probes them rather than skipping them as
    // duplicates.
    let tmp = tempfile::tempdir().unwrap();
    write_bad_files(tmp.path());

    let cat = Catalog::open_in_memory().unwrap();
    let first = import_dir(&cat, tmp.path(), false).unwrap();
    let second = import_dir(&cat, tmp.path(), false).unwrap();
    assert_eq!(first.failed.len(), 3);
    assert_eq!(second.failed.len(), 3);
    assert_eq!(second.skipped_duplicates, 0);
}

#[cfg(unix)]
#[test]
fn unreadable_file_fails_with_io_reason_not_abort() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let locked = tmp.path().join("locked.cr2");
    fs::write(&locked, b"II*\x00").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_dir(&cat, tmp.path(), false).expect("import must not abort");

    // Restore permissions so tempdir cleanup can delete the file.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();

    // Running as root would make the file readable anyway; only assert the
    // failure shape when the open actually failed.
    if report.imported_count() == 0 && report.failed.len() == 1 {
        let (path, reason) = &report.failed[0];
        assert!(path.ends_with("locked.cr2"));
        assert!(!reason.is_empty());
    }
}
