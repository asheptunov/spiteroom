//! Roll-file import E2E (#24) against a multi-frame RAW-burst CR3 fixture.
//!
//! `canon_r6ii_roll.CR3` is a 3-frame roll constructed from the CC0 R6 II
//! sample on raw.pixls.us (see `samples/SOURCES.md`): the CRX raw trak and
//! CTMD metadata trak carry three samples, so rawler reports and decodes
//! three frames exactly as it does for an in-camera burst. Fixture-gated
//! like every other sample test — required in CI via `RPE_REQUIRE_SAMPLES`.

use rpe_catalog::{import_dir_with, Catalog, FileHandling, ImportOptions, RollPolicy};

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

/// #153 — Add mode with extraction: each frame becomes its own standalone DNG,
/// so per-frame delete is safe, and the original container is reported for the
/// caller to remove.
#[test]
fn extract_add_mode_makes_each_frame_a_standalone_deletable_file() {
    let Some(roll) = roll_fixture() else { return };
    let frames = rpe_core::frame_count(&roll).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let container = tmp.path().join(ROLL_FIXTURE);
    std::fs::copy(&roll, &container).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let opts = ImportOptions {
        rolls: RollPolicy::Unpack,
        handling: FileHandling::Add,
        extract_frames: true,
    };
    let report = import_dir_with(&cat, tmp.path(), false, opts.clone()).unwrap();
    assert_eq!(report.imported_count(), frames);
    assert_eq!(report.roll_frames_imported, frames);
    assert_eq!(report.rolls_extracted, 1);
    // The in-place original stays on disk and may be offered for removal.
    let [burst] = &report.extracted_bursts[..] else {
        panic!("one burst was extracted")
    };
    assert_eq!((&burst.path, burst.frames), (&container, frames));
    rpe_catalog::review_burst(&cat, burst).unwrap();
    assert!(
        container.exists(),
        "catalog must not delete the original itself"
    );

    // Every asset owns exactly one physical file: its own distinct DNG path, a
    // single frame (index 0), decodable and single-frame. (This fixture's three
    // frames are pixel-identical, so their DNGs can hash the same — what matters
    // is that each frame is a *separate file*, which makes per-frame delete safe.)
    let assets = cat.all_assets().unwrap();
    assert_eq!(assets.len(), frames);
    let mut paths: Vec<_> = assets.iter().map(|a| a.path.clone()).collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), frames, "each frame has its own file");
    for a in &assets {
        assert_eq!(a.frame_index, 0, "extracted frames are single-frame files");
        assert_eq!(a.path.extension().unwrap(), "dng");
        assert!(a.path.exists());
        assert_eq!(rpe_core::frame_count(&a.path).unwrap(), 1);
        // The stored content hash is the DNG's real bytes, so rescan/relink
        // (which matches moved files by hash) works for extracted frames.
        assert_eq!(
            a.content_hash,
            sha256_file(&a.path),
            "content hash matches the DNG on disk"
        );
    }

    // Delete safety: removing one frame's asset finds no other reference to its
    // file, so the file can be trashed without harming the other frames.
    let removed = cat.remove_asset(assets[0].id).unwrap();
    assert_eq!(
        removed.other_refs, 0,
        "no other asset shares the frame's file"
    );
    assert_eq!(removed.path, assets[0].path);
}

/// #153 — re-importing an already-extracted container is a per-frame no-op
/// (recognised by roll_origin), and it leaves no orphan DNGs behind.
#[test]
fn extract_reimport_is_a_noop_without_orphans() {
    let Some(roll) = roll_fixture() else { return };
    let frames = rpe_core::frame_count(&roll).unwrap();

    // Copy mode keeps the source container in place, so we can re-import it.
    let src = tempfile::tempdir().unwrap();
    std::fs::copy(&roll, src.path().join(ROLL_FIXTURE)).unwrap();
    let dest = tempfile::tempdir().unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let opts = ImportOptions {
        rolls: RollPolicy::Unpack,
        handling: FileHandling::Copy {
            dest: dest.path().to_path_buf(),
            dated: false,
        },
        extract_frames: true,
    };
    let first = import_dir_with(&cat, src.path(), false, opts.clone()).unwrap();
    assert_eq!(first.imported_count(), frames);
    assert_eq!(first.rolls_extracted, 1);
    assert!(
        first.extracted_bursts.is_empty(),
        "Copy mode leaves the source untouched"
    );
    let dngs_after_first = count_dngs(dest.path());
    assert_eq!(dngs_after_first, frames);

    // Re-import the same source container: every frame dedups on its origin, and
    // the freshly re-extracted DNGs are cleaned up rather than left as litter.
    let again = import_dir_with(&cat, src.path(), false, opts).unwrap();
    assert_eq!(again.imported_count(), 0, "nothing new imported");
    assert_eq!(again.skipped_duplicates, frames, "every frame recognised");
    assert_eq!(
        count_dngs(dest.path()),
        dngs_after_first,
        "re-import left no orphan DNGs"
    );
    assert_eq!(cat.all_assets().unwrap().len(), frames);
}

fn count_dngs(dir: &std::path::Path) -> usize {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "dng"))
        .count()
}

fn sha256_file(path: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).unwrap();
    format!("{:x}", Sha256::digest(&bytes))
}
