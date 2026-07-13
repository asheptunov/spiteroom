//! Burst-frame extraction (#153): every frame of a multi-frame roll must
//! extract into a standalone, single-frame DNG that decodes bit-identically to
//! the source frame. Fixture-gated on the CC0 Canon R6 II roll, like the other
//! sample tests (`RPE_REQUIRE_SAMPLES` makes it mandatory in CI).

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

fn roll_fixture() -> Option<std::path::PathBuf> {
    rpe_core::test_support::fixtures_or_skip(&[ROLL_FIXTURE]).map(|mut v| v.remove(0))
}

#[test]
fn extracts_each_frame_to_a_faithful_single_frame_dng() {
    let Some(roll) = roll_fixture() else { return };
    let n = rpe_core::frame_count(&roll).unwrap();
    assert!(n > 1, "fixture isn't a roll ({n} frame(s))");

    let tmp = tempfile::tempdir().unwrap();
    for frame in 0..n {
        let dng = tmp.path().join(format!("frame_{frame}.dng"));
        rpe_core::extract_frame_to_dng(&roll, frame, &dng)
            .unwrap_or_else(|e| panic!("extract frame {frame}: {e}"));

        // Standalone and single-frame.
        assert!(dng.exists(), "frame {frame} DNG written");
        assert_eq!(
            rpe_core::frame_count(&dng).unwrap(),
            1,
            "frame {frame} DNG is single-frame"
        );

        // Bit-identical to the source frame: same dims, same sensor samples.
        let src = rpe_core::decode_frame(&roll, frame).unwrap();
        let out = rpe_core::decode_frame(&dng, 0).unwrap();
        assert_eq!(
            (src.width, src.height),
            (out.width, out.height),
            "frame {frame} dims"
        );
        assert_eq!(
            src.samples, out.samples,
            "frame {frame} samples bit-identical"
        );
    }
}

#[test]
fn a_failed_extraction_leaves_no_output_file() {
    // An out-of-range frame index can't extract; the (empty/partial) output
    // must be cleaned up so a caller never mistakes it for a good frame.
    let Some(roll) = roll_fixture() else { return };
    let n = rpe_core::frame_count(&roll).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dng = tmp.path().join("bad.dng");
    assert!(rpe_core::extract_frame_to_dng(&roll, n + 5, &dng).is_err());
    assert!(!dng.exists(), "no leftover file after a failed extraction");
}
