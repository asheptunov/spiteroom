//! Import Phase 3 (#69) E2E: Copy file handling — copies land in the (dated)
//! destination layout, are verified, never overwrite, and bytes the library
//! already holds are pointed at rather than duplicated. Sources are never
//! touched.
//!
//! Collision/failure mechanics run on synthetic files (a copy only happens
//! after a successful probe, so those paths need the real roll fixture, gated
//! like every sample test).

use std::fs;
use std::path::{Path, PathBuf};

use rpe_catalog::{import_files, Catalog, FileHandling, ImportOptions, RollPolicy};

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

fn roll_fixture() -> Option<PathBuf> {
    rpe_core::test_support::fixtures_or_skip(&[ROLL_FIXTURE]).map(|mut v| v.remove(0))
}

fn copy_options(dest: &Path, dated: bool) -> ImportOptions {
    ImportOptions {
        rolls: RollPolicy::First,
        handling: FileHandling::Copy {
            dest: dest.to_path_buf(),
            dated,
        },
        extract_frames: false,
    }
}

/// Every file under `dir`, relative to it, sorted.
fn tree(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            e.path()
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .to_string()
        })
        .collect();
    out.sort();
    out
}

#[test]
fn copy_lands_in_dated_layout_and_catalog_points_at_the_copy() {
    let Some(roll) = roll_fixture() else { return };
    let src_dir = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let source = src_dir.path().join("IMG_0001.CR3");
    fs::copy(&roll, &source).unwrap();
    let source_bytes = fs::metadata(&source).unwrap().len();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(
        &cat,
        std::slice::from_ref(&source),
        copy_options(dest.path(), true),
    )
    .unwrap();

    assert_eq!(report.imported_count(), 1);
    assert_eq!(report.copied, 1);
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    // Exactly one copy, in YYYY/YYYY-MM-DD/ taken from the capture date.
    let copies = tree(dest.path());
    assert_eq!(copies.len(), 1);
    let rel = Path::new(&copies[0]);
    let parts: Vec<_> = rel.components().collect();
    assert_eq!(parts.len(), 3, "YYYY/YYYY-MM-DD/file: {rel:?}");
    let year = parts[0].as_os_str().to_string_lossy();
    let day = parts[1].as_os_str().to_string_lossy();
    assert_eq!(year.len(), 4, "year folder: {year}");
    assert!(
        day.starts_with(&*year) && day.len() == 10,
        "day folder: {day}"
    );
    assert_eq!(parts[2].as_os_str(), "IMG_0001.CR3");

    // The catalog points at the copy; the copy is byte-complete; the source
    // is still where it was.
    let asset = cat.find_by_path(dest.path().join(rel)).unwrap();
    assert!(asset.is_some(), "asset catalogued at the copy's path");
    assert_eq!(
        fs::metadata(dest.path().join(rel)).unwrap().len(),
        source_bytes
    );
    assert!(source.exists(), "source untouched");
}

#[test]
fn reimporting_the_same_bytes_copies_nothing_new() {
    let Some(roll) = roll_fixture() else { return };
    let src_dir = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let first = src_dir.path().join("card_a.CR3");
    let second = src_dir.path().join("card_b.CR3"); // same bytes, other path
    fs::copy(&roll, &first).unwrap();
    fs::copy(&roll, &second).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let run1 = import_files(
        &cat,
        std::slice::from_ref(&first),
        copy_options(dest.path(), true),
    )
    .unwrap();
    assert_eq!((run1.imported_count(), run1.copied), (1, 1));

    // Same bytes from a different source path: recognized by hash before any
    // copy — no second file appears, the frame dedups.
    let run2 = import_files(
        &cat,
        std::slice::from_ref(&second),
        copy_options(dest.path(), true),
    )
    .unwrap();
    assert_eq!(run2.copied, 0, "no duplicate copy");
    assert_eq!(run2.imported_count(), 0);
    assert_eq!(run2.skipped_duplicates, 1);
    assert_eq!(tree(dest.path()).len(), 1, "still exactly one copy on disk");
}

#[test]
fn identical_files_in_one_run_share_one_copy() {
    let Some(roll) = roll_fixture() else { return };
    let src_dir = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let a = src_dir.path().join("a.CR3");
    let b = src_dir.path().join("b.CR3");
    fs::copy(&roll, &a).unwrap();
    fs::copy(&roll, &b).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(&cat, &[a, b], copy_options(dest.path(), false)).unwrap();

    assert_eq!(report.copied, 1, "second identical file reuses the copy");
    assert_eq!(report.imported_count(), 1);
    assert_eq!(report.skipped_duplicates, 1);
    assert_eq!(tree(dest.path()).len(), 1);
}

#[test]
fn flat_mode_and_name_collisions_never_overwrite() {
    let Some(roll) = roll_fixture() else { return };
    let src_dir = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let source = src_dir.path().join("IMG_0001.CR3");
    fs::copy(&roll, &source).unwrap();

    // A different file already sits at the copy's flat destination name.
    let squatter = dest.path().join("IMG_0001.CR3");
    fs::write(&squatter, b"someone else's bytes").unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(
        &cat,
        std::slice::from_ref(&source),
        copy_options(dest.path(), false),
    )
    .unwrap();

    assert_eq!(report.copied, 1);
    assert_eq!(
        tree(dest.path()),
        ["IMG_0001-1.CR3", "IMG_0001.CR3"],
        "the copy took a suffixed name; the squatter is untouched"
    );
    assert_eq!(
        fs::read(&squatter).unwrap(),
        b"someone else's bytes",
        "never overwrite"
    );
    let copied_path = dest.path().join("IMG_0001-1.CR3");
    assert!(cat.find_by_path(&copied_path).unwrap().is_some());
}

#[test]
fn an_interrupted_runs_leftover_copy_is_reused_not_suffixed() {
    let Some(roll) = roll_fixture() else { return };
    let src_dir = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let source = src_dir.path().join("IMG_0001.CR3");
    fs::copy(&roll, &source).unwrap();

    // The very same bytes already sit at the destination name (say, a copy
    // that landed before a cancel) — but nothing is catalogued yet.
    fs::copy(&roll, dest.path().join("IMG_0001.CR3")).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(
        &cat,
        std::slice::from_ref(&source),
        copy_options(dest.path(), false),
    )
    .unwrap();

    assert_eq!(report.imported_count(), 1);
    assert_eq!(tree(dest.path()).len(), 1, "reused, no IMG_0001-1.CR3");
}

#[test]
fn unprobeable_files_fail_before_any_copy_and_undecodable_dests_report() {
    let src_dir = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let bad = src_dir.path().join("bad.arw");
    fs::write(&bad, b"not really an arw").unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(
        &cat,
        std::slice::from_ref(&bad),
        copy_options(dest.path(), true),
    )
    .unwrap();

    assert_eq!(report.imported_count(), 0);
    assert_eq!(report.copied, 0);
    assert_eq!(report.failed.len(), 1);
    assert!(tree(dest.path()).is_empty(), "nothing was copied");
}
