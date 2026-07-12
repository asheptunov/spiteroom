//! Import Phase 2 (#68) E2E: the split pipeline a background import drives —
//! `split_new_paths` (pre-flight), `probe_files` (parallel, cancelable,
//! catalog-free), `insert_probed` (serial single-writer stage) — and that the
//! split produces exactly what the blocking `import_files` does.
//!
//! Cancel/streaming mechanics run on synthetic files; the real-decode paths
//! reuse the roll fixture, gated like every sample test.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rpe_catalog::{
    import_files, insert_probed, probe_files, split_new_paths, Catalog, ImportReport, ProbePlan,
    ProbedFile, RollPolicy,
};

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

fn roll_fixture() -> Option<PathBuf> {
    rpe_core::test_support::fixtures_or_skip(&[ROLL_FIXTURE]).map(|mut v| v.remove(0))
}

/// Run the split pipeline the way a worker + UI thread pair does, minus the
/// threads: pre-flight, probe everything (collecting the stream), insert.
fn split_pipeline_import(cat: &Catalog, paths: Vec<PathBuf>, rolls: RollPolicy) -> ImportReport {
    let (to_probe, already_catalogued) = split_new_paths(cat, paths).unwrap();
    let mut report = ImportReport {
        skipped_duplicates: already_catalogued,
        ..ImportReport::default()
    };
    let probed: Mutex<Vec<ProbedFile>> = Mutex::new(Vec::new());
    probe_files(
        &to_probe,
        &ProbePlan::add(rolls),
        &AtomicBool::new(false),
        &|f| probed.lock().unwrap().push(f),
    );
    let mut probed = probed.into_inner().unwrap();
    probed.sort_by(|a, b| a.path.cmp(&b.path)); // arrival order is nondeterministic
    for file in probed {
        insert_probed(cat, file, None, &mut report).unwrap();
    }
    report
}

#[test]
fn split_pipeline_matches_the_blocking_import() {
    let Some(roll) = roll_fixture() else { return };
    let stage = |tmp: &Path| -> Vec<PathBuf> {
        let staged = tmp.join(ROLL_FIXTURE);
        fs::copy(&roll, &staged).unwrap();
        let bad = tmp.join("bad.arw");
        fs::write(&bad, b"not really an arw").unwrap();
        vec![staged, bad]
    };

    let tmp = tempfile::tempdir().unwrap();
    let paths = stage(tmp.path());

    let blocking_cat = Catalog::open_in_memory().unwrap();
    let blocking = import_files(&blocking_cat, &paths, RollPolicy::Unpack).unwrap();

    let split_cat = Catalog::open_in_memory().unwrap();
    let split = split_pipeline_import(&split_cat, paths.clone(), RollPolicy::Unpack);

    assert_eq!(split.imported_count(), blocking.imported_count());
    assert!(split.imported_count() > 1, "the roll unpacked");
    assert_eq!(split.failed.len(), blocking.failed.len());
    assert_eq!(split.rolls_detected, blocking.rolls_detected);
    assert_eq!(split.roll_frames_imported, blocking.roll_frames_imported);
    assert_eq!(split_cat.count().unwrap(), blocking_cat.count().unwrap());

    // A rerun path-dedups the imported roll up front; the bad file never
    // entered the catalog, so it's re-probed and fails again.
    let rerun = split_pipeline_import(&split_cat, paths, RollPolicy::Unpack);
    assert_eq!(rerun.imported_count(), 0);
    assert_eq!(
        rerun.skipped_duplicates, 1,
        "the roll is already catalogued"
    );
    assert_eq!(rerun.failed.len(), 1);
}

#[test]
fn insert_probed_dedups_frames_already_in_the_catalog() {
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let first_pass = tmp.path().join("card1.CR3");
    let second_pass = tmp.path().join("card2.CR3");
    fs::copy(&roll, &first_pass).unwrap();
    fs::copy(&roll, &second_pass).unwrap();

    // Frame 0 enters the catalog via the blocking import (First policy).
    let cat = Catalog::open_in_memory().unwrap();
    import_files(&cat, std::slice::from_ref(&first_pass), RollPolicy::First).unwrap();

    // The same bytes at a new path pass the path pre-flight, but insertion
    // still skips frame 0 by (hash, frame) and only adds the rest.
    let report = split_pipeline_import(&cat, vec![second_pass], RollPolicy::Unpack);
    assert_eq!(report.skipped_duplicates, 1, "frame 0 is a content dup");
    assert!(report.imported_count() > 0, "the remaining frames are new");
}

#[test]
fn split_new_paths_separates_already_catalogued_paths() {
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let catalogued = tmp.path().join("old.CR3");
    let fresh = tmp.path().join("new.arw");
    fs::copy(&roll, &catalogued).unwrap();
    fs::write(&fresh, b"garbage").unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    import_files(&cat, std::slice::from_ref(&catalogued), RollPolicy::First).unwrap();

    let (new, already) = split_new_paths(&cat, vec![catalogued, fresh.clone()]).unwrap();
    assert_eq!(new, [fresh]);
    assert_eq!(already, 1);
}

#[test]
fn probe_files_streams_every_file_when_never_cancelled() {
    let tmp = tempfile::tempdir().unwrap();
    let paths: Vec<PathBuf> = (0..8)
        .map(|i| {
            let p = tmp.path().join(format!("f{i}.arw"));
            fs::write(&p, b"garbage").unwrap();
            p
        })
        .collect();

    let streamed = Mutex::new(Vec::new());
    let plan = ProbePlan::add(RollPolicy::Unpack);
    probe_files(&paths, &plan, &AtomicBool::new(false), &|f| {
        streamed.lock().unwrap().push(f.path.clone())
    });
    let mut streamed = streamed.into_inner().unwrap();
    streamed.sort();
    assert_eq!(streamed, paths, "one ProbedFile per input, none lost");
}

#[test]
fn probe_files_cancel_stops_between_files() {
    let tmp = tempfile::tempdir().unwrap();
    let total = 256;
    let paths: Vec<PathBuf> = (0..total)
        .map(|i| {
            let p = tmp.path().join(format!("f{i:03}.arw"));
            fs::write(&p, b"garbage").unwrap();
            p
        })
        .collect();

    // Cancelling before the run means nothing is even probed.
    let touched = AtomicBool::new(false);
    let plan = ProbePlan::add(RollPolicy::Unpack);
    probe_files(&paths, &plan, &AtomicBool::new(true), &|_| {
        touched.store(true, Ordering::Relaxed)
    });
    assert!(
        !touched.load(Ordering::Relaxed),
        "pre-cancelled run is a no-op"
    );

    // Cancelling mid-run (from the sink, like a UI cancel click) stops the
    // remaining files; only work already in flight still lands.
    let cancel = AtomicBool::new(false);
    let streamed = Mutex::new(0usize);
    probe_files(&paths, &plan, &cancel, &|_| {
        cancel.store(true, Ordering::Relaxed);
        *streamed.lock().unwrap() += 1;
    });
    let streamed = streamed.into_inner().unwrap();
    assert!(streamed >= 1, "the file that triggered the cancel landed");
    assert!(
        streamed < total,
        "cancel stopped the bulk of the run ({streamed} of {total} streamed)"
    );
}
