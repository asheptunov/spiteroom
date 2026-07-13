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
fn extracted_dng_has_no_embedded_preview_but_renders_one() {
    // #170: an extracted frame carries only the mosaic, so the grid's usual
    // preview source (the embedded camera JPEG) comes up empty — but we can
    // still render a preview straight from the raw sensor data.
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dng = tmp.path().join("frame_0.dng");
    rpe_core::extract_frame_to_dng(&roll, 0, &dng).unwrap();

    assert!(
        rpe_core::embedded_preview(&dng).unwrap().is_none(),
        "extracted DNG has no embedded preview (the #170 gap)"
    );

    let max_dim = 1600;
    let p = rpe_core::render_preview(&dng, max_dim).expect("render preview from raw");
    assert!(
        p.width > 0 && p.height > 0,
        "rendered preview has real pixels"
    );
    assert_eq!(
        p.rgba.len(),
        p.width as usize * p.height as usize * 4,
        "rgba buffer length matches dimensions"
    );
    assert!(
        p.width.max(p.height) as usize <= max_dim,
        "longer side is capped at max_dim ({}x{})",
        p.width,
        p.height
    );
    // The proxy is downsampled from the sensor, never upscaled past it.
    let src = rpe_core::decode_frame(&roll, 0).unwrap();
    assert!(
        p.width.max(p.height) as usize <= src.width.max(src.height),
        "rendered proxy is not larger than the source frame"
    );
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
