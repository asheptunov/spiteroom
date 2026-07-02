//! Roll-file import E2E (#24) — needs a real multi-frame RAW-burst CR3.
//!
//! Deliberately **soft-gated** (skips even under `RPE_REQUIRE_SAMPLES`): no
//! redistributable roll sample exists yet (raw.pixls.us has none), so CI must
//! not fail until one is shot and uploaded to the `test-fixtures` release
//! under this exact name. Once it is, this test starts running everywhere.

use rpe_catalog::{import_dir_with, Catalog, RollPolicy};

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

fn roll_fixture() -> Option<std::path::PathBuf> {
    let p = rpe_core::test_support::samples_dir().join(ROLL_FIXTURE);
    if p.exists() {
        Some(p)
    } else {
        eprintln!(
            "skipping: no roll fixture at {} (pending a real R6 II RAW-burst sample)",
            p.display()
        );
        None
    }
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

    // Frames are distinct assets sharing the file, indexed 0..frames.
    let mut assets = cat.all_assets().unwrap();
    assets.sort_by_key(|a| a.frame_index);
    let indices: Vec<u32> = assets.iter().map(|a| a.frame_index).collect();
    assert_eq!(indices, (0..frames as u32).collect::<Vec<_>>());
    assert!(assets
        .windows(2)
        .all(|w| w[0].path == w[1].path && w[0].content_hash == w[1].content_hash));

    // Re-import is a per-frame no-op, not a partial re-add.
    let again = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert_eq!(again.imported_count(), 0);
    assert_eq!(again.skipped_duplicates, 1, "whole file skipped by path");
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
