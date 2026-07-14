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
fn extracted_dng_embeds_a_preview_and_renders_one_from_raw() {
    // Extracted frames embed a small preview + thumbnail JPEG, so they show an
    // image in the grid (and in Finder/Lightroom) with no demosaic. Because they
    // still carry the full mosaic, `render_preview` can also rebuild a preview
    // straight from the raw — the fallback for frames extracted before previews
    // were embedded, and for any other preview-less RAW (#170).
    let Some(roll) = roll_fixture() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dng = tmp.path().join("frame_0.dng");
    rpe_core::extract_frame_to_dng(&roll, 0, &dng).unwrap();

    // The DNG now carries an embedded preview.
    let embedded = rpe_core::embedded_preview(&dng)
        .unwrap()
        .expect("extracted DNG embeds a preview");
    assert!(
        embedded.width > 0 && embedded.height > 0,
        "embedded preview has real pixels"
    );
    assert_eq!(
        embedded.rgba.len(),
        embedded.width as usize * embedded.height as usize * 4,
        "embedded rgba length matches dimensions"
    );

    // `render_preview` still works straight from the mosaic, capped at max_dim
    // and never upscaled past the source frame.
    let max_dim = 1600;
    let rendered = rpe_core::render_preview(&dng, max_dim).expect("render preview from raw");
    assert!(
        rendered.width > 0 && rendered.height > 0,
        "rendered preview has real pixels"
    );
    assert!(
        rendered.width.max(rendered.height) as usize <= max_dim,
        "longer side is capped at max_dim ({}x{})",
        rendered.width,
        rendered.height
    );
    let src = rpe_core::decode_frame(&roll, 0).unwrap();
    assert!(
        rendered.width.max(rendered.height) as usize <= src.width.max(src.height),
        "rendered proxy is not larger than the source frame"
    );

    // Both routes orient the frame the same way — this would fail if the
    // embedded preview were double-rotated relative to the render.
    assert_eq!(
        embedded.width >= embedded.height,
        rendered.width >= rendered.height,
        "embedded ({}x{}) and rendered ({}x{}) previews agree on orientation",
        embedded.width,
        embedded.height,
        rendered.width,
        rendered.height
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
