//! Import Phase 1 (#67) E2E: `scan_dir` (dialog preview — discovery without
//! hashing) and `import_files` (importing an explicit checked subset).
//!
//! Scanning is pure discovery, so most of this runs on synthetic files; the
//! real-decode paths reuse the roll fixture, gated like every sample test.

use std::fs;
use std::path::{Path, PathBuf};

use rpe_catalog::{import_files, scan_dir, Catalog, RollPolicy};

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

fn roll_fixture() -> Option<PathBuf> {
    rpe_core::test_support::fixtures_or_skip(&[ROLL_FIXTURE]).map(|mut v| v.remove(0))
}

/// A source folder shaped like a card dump: two supported files (one nested),
/// plus a file no scan should ever see.
fn write_source_tree(dir: &Path) {
    fs::write(dir.join("b.arw"), b"not really an arw").unwrap();
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(dir.join("sub").join("a.nef"), b"not really a nef either").unwrap();
    fs::write(dir.join("notes.txt"), b"not a photo").unwrap();
}

#[test]
fn scan_lists_supported_files_sorted_with_sizes() {
    let tmp = tempfile::tempdir().unwrap();
    write_source_tree(tmp.path());

    let cat = Catalog::open_in_memory().unwrap();
    let scan = scan_dir(&cat, tmp.path(), true).unwrap();

    let names: Vec<_> = (scan.iter())
        .map(|c| c.path.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, ["b.arw", "a.nef"], "sorted by path, no notes.txt");
    assert_eq!(scan[0].file_size, "not really an arw".len() as u64);
    assert!(scan.iter().all(|c| !c.already_imported));

    // Nothing was imported (or even hashed) by scanning.
    assert_eq!(cat.count().unwrap(), 0);
}

#[test]
fn scan_respects_the_recursive_toggle() {
    let tmp = tempfile::tempdir().unwrap();
    write_source_tree(tmp.path());

    let cat = Catalog::open_in_memory().unwrap();
    let flat = scan_dir(&cat, tmp.path(), false).unwrap();
    assert_eq!(flat.len(), 1, "top level only");
    assert!(flat[0].path.ends_with("b.arw"));
}

#[test]
fn scan_flags_files_already_catalogued_by_path() {
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let staged = tmp.path().join(ROLL_FIXTURE);
    fs::copy(&roll, &staged).unwrap();
    fs::write(tmp.path().join("new.arw"), b"garbage").unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    import_files(&cat, std::slice::from_ref(&staged), RollPolicy::Unpack).unwrap();

    let scan = scan_dir(&cat, tmp.path(), false).unwrap();
    let flags: Vec<(String, bool)> = (scan.iter())
        .map(|c| {
            let name = c.path.file_name().unwrap().to_string_lossy().to_string();
            (name, c.already_imported)
        })
        .collect();
    assert_eq!(
        flags,
        [
            (ROLL_FIXTURE.to_string(), true),
            ("new.arw".to_string(), false)
        ],
        "every frame of an imported roll counts as one already-imported file"
    );
}

#[test]
fn import_files_imports_exactly_the_given_subset() {
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let checked = tmp.path().join("checked.CR3");
    let unchecked = tmp.path().join("unchecked.CR3");
    fs::copy(&roll, &checked).unwrap();
    fs::copy(&roll, &unchecked).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(&cat, std::slice::from_ref(&checked), RollPolicy::First).unwrap();
    assert_eq!(report.imported_count(), 1, "First takes one frame per roll");
    assert_eq!(report.rolls_detected, 1);

    // Only the checked file entered the catalog.
    assert!(cat.find_by_path(&checked).unwrap().is_some());
    assert!(cat.find_by_path(&unchecked).unwrap().is_none());

    // Re-importing the same file is a clean skip, same as a directory rerun.
    let rerun = import_files(&cat, std::slice::from_ref(&checked), RollPolicy::First).unwrap();
    assert_eq!(rerun.imported_count(), 0);
    assert_eq!(rerun.skipped_duplicates, 1);
}

/// #231: a file matching a *hidden* asset scans in as importable (not
/// "already in catalog") and re-importing it restores (un-hides) the
/// existing row instead of duplicating or silently skipping it.
#[test]
fn reimporting_a_hidden_file_restores_it_instead_of_duplicating() {
    let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    let path = paths[0].clone();

    let cat = Catalog::open_in_memory().unwrap();
    let first = import_files(&cat, std::slice::from_ref(&path), RollPolicy::Unpack).unwrap();
    assert_eq!(first.imported_count(), 1);
    let id = first.imported[0];

    assert_eq!(cat.hide_assets(&[id]).unwrap(), 1);
    assert_eq!(cat.all_assets().unwrap().len(), 0, "hidden, not visible");

    // A rescan of the same path no longer reads as "already in catalog" —
    // it's importable again (that's what lets it be checked/re-imported).
    let scan = scan_dir(&cat, path.parent().unwrap(), false).unwrap();
    let candidate = scan.iter().find(|c| c.path == path).unwrap();
    assert!(
        !candidate.already_imported,
        "a hidden match must not block re-import"
    );

    let second = import_files(&cat, std::slice::from_ref(&path), RollPolicy::Unpack).unwrap();
    assert_eq!(second.imported_count(), 0, "restored, not re-inserted");
    assert_eq!(second.restored, 1);
    assert_eq!(second.skipped_duplicates, 0);

    let restored = cat.get(id).unwrap().unwrap();
    assert!(!restored.hidden);
    assert_eq!(cat.all_assets().unwrap().len(), 1, "visible again");
    assert_eq!(cat.count().unwrap(), 1, "no duplicate row was created");
}

#[test]
fn import_files_reports_bad_files_and_ignores_unsupported_ones() {
    let tmp = tempfile::tempdir().unwrap();
    write_source_tree(tmp.path());

    let cat = Catalog::open_in_memory().unwrap();
    let picked = vec![
        tmp.path().join("b.arw"),             // recognized but undecodable
        tmp.path().join("notes.txt"),         // unsupported: ignored, not failed
        tmp.path().join("sub").join("a.nef"), // recognized but undecodable
    ];
    let report = import_files(&cat, &picked, RollPolicy::Unpack).unwrap();

    assert_eq!(report.imported_count(), 0);
    let mut failed: Vec<_> = (report.failed.iter())
        .map(|(p, reason)| {
            assert!(!reason.is_empty());
            p.file_name().unwrap().to_string_lossy().to_string()
        })
        .collect();
    failed.sort();
    assert_eq!(failed, ["a.nef", "b.arw"], "txt is ignored, not failed");
    assert_eq!(cat.count().unwrap(), 0);
}

#[test]
fn streaming_discovery_stops_after_delivering_a_batch() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    for i in 0..201 {
        std::fs::write(dir.path().join(format!("{i}.arw")), [42]).unwrap();
    }
    let cancel = AtomicBool::new(false);
    let mut found = Vec::new();
    rpe_catalog::import::discover_streaming(dir.path(), true, &cancel, &mut |batch| {
        found.extend(batch);
        cancel.store(true, Ordering::Relaxed);
    })
    .unwrap();
    assert_eq!(found.len(), 200);
    let paths: std::collections::HashSet<_> = found.iter().map(|(path, _)| path).collect();
    assert_eq!(paths.len(), 200);
    assert!(found.iter().all(|(_, size)| *size == 1));
}
