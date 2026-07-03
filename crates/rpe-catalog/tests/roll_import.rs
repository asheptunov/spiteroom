//! Roll-file import E2E (#24) against a multi-frame RAW-burst CR3 fixture.
//!
//! `canon_r6ii_roll.CR3` is a 3-frame roll constructed from the CC0 R6 II
//! sample on raw.pixls.us (see `samples/SOURCES.md`): the CRX raw trak and
//! CTMD metadata trak carry three samples, so rawler reports and decodes
//! three frames exactly as it does for an in-camera burst. Fixture-gated
//! like every other sample test — required in CI via `RPE_REQUIRE_SAMPLES`.

use rpe_catalog::{import_dir_with, Catalog, RollPolicy};

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

fn roll_fixture() -> Option<std::path::PathBuf> {
    rpe_core::test_support::fixtures_or_skip(&[ROLL_FIXTURE]).map(|mut v| v.remove(0))
}

#[test]
fn roll_file_unpacks_one_asset_per_frame() {
    let Some(roll) = roll_fixture() else { return };
    let frames = rpe_core::frame_count(&roll).unwrap();
    assert!(frames > 1, "fixture isn't a roll ({frames} frame(s))");

    // Stage the roll in its own dir so the import sees exactly one file.
    let tmp = tempfile::tempdir().unwrap();
    std::fs::copy(&roll, tmp.path().join(ROLL_FIXTURE)).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert_eq!(report.rolls_detected, 1);
    assert_eq!(report.imported_count(), frames);
    assert_eq!(report.roll_frames_imported, frames);

    // Frames are distinct assets sharing the file, indexed 0..frames, and
    // list names disambiguate everything after the first frame.
    let mut assets = cat.all_assets().unwrap();
    assets.sort_by_key(|a| a.frame_index);
    let indices: Vec<u32> = assets.iter().map(|a| a.frame_index).collect();
    assert_eq!(indices, (0..frames as u32).collect::<Vec<_>>());
    assert!(assets
        .windows(2)
        .all(|w| w[0].path == w[1].path && w[0].content_hash == w[1].content_hash));
    assert_eq!(assets[0].display_name(), ROLL_FIXTURE);
    assert_eq!(assets[1].display_name(), format!("{ROLL_FIXTURE}#1"));

    // Re-import is a per-frame no-op, not a partial re-add.
    let again = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert_eq!(again.imported_count(), 0);
    assert_eq!(again.skipped_duplicates, 1, "whole file skipped by path");

    // A copy under a new path is caught by (hash, frame) dedup per frame —
    // the path check can't see it, and hash alone would only skip frame 0.
    std::fs::copy(&roll, tmp.path().join("copy.CR3")).unwrap();
    let copied = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert_eq!(copied.imported_count(), 0);
    assert_eq!(
        copied.skipped_duplicates,
        1 + frames,
        "original by path + every copied frame by (hash, frame)"
    );
}

#[test]
fn roll_policies_first_and_skip() {
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    std::fs::copy(&roll, tmp.path().join(ROLL_FIXTURE)).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let first = import_dir_with(&cat, tmp.path(), false, RollPolicy::First).unwrap();
    assert_eq!(first.imported_count(), 1);
    assert_eq!(first.roll_frames_imported, 1);

    let cat = Catalog::open_in_memory().unwrap();
    let skip = import_dir_with(&cat, tmp.path(), false, RollPolicy::Skip).unwrap();
    assert_eq!(skip.imported_count(), 0);
    assert_eq!(skip.rolls_detected, 1, "skipped rolls are still reported");
}
