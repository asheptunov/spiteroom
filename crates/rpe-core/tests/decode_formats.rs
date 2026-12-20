//! Multi-format decode → render smoke test (M3 / A3).
//!
//! No RAW files ship in the repo, so this is **fixture-gated**: it discovers
//! real samples at runtime and asserts the same invariants on each, regardless
//! of format (ARW, CR2/CR3, NEF, RAF, DNG, …). With no samples present it skips,
//! exactly like the other fixture-dependent tests (`scripts/fetch-sample.sh`).
//!
//! Point it at a directory of RAWs with `RPE_SAMPLE_DIR=/path/to/raws`, or drop
//! files in `<workspace>/samples`. This is what turns "we support format X" from
//! a claim into a check: drop an X file in and the suite validates it end to end.

use std::path::PathBuf;

use rpe_core::{
    decode, decode_frame, frame_count, is_supported, probe, CpuRenderer, DevelopSettings,
    RenderParams, Renderer,
};

/// Where to look for sample RAWs: `$RPE_SAMPLE_DIR` if set, else the workspace
/// `samples/` directory that `scripts/fetch-sample.sh` populates.
fn sample_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("RPE_SAMPLE_DIR") {
        return PathBuf::from(dir);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// Every supported RAW directly inside the sample dir (non-recursive).
fn samples() -> Vec<PathBuf> {
    let dir = sample_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_supported(p))
        .collect();
    files.sort();
    files
}

#[test]
fn every_sample_probes_decodes_and_renders() {
    let files = samples();
    if files.is_empty() {
        eprintln!(
            "skipping: no sample RAWs in {} (set RPE_SAMPLE_DIR or run scripts/fetch-sample.sh)",
            sample_dir().display()
        );
        return;
    }

    let mut validated: Vec<String> = Vec::new();
    let mut non_bayer_verified = false;

    for path in &files {
        let label = path.file_name().unwrap().to_string_lossy().to_string();

        // 1. Cheap metadata probe: sane sensor specs.
        let md = probe(path).unwrap_or_else(|e| panic!("{label}: probe failed: {e}"));
        assert!(
            md.width > 0 && md.height > 0,
            "{label}: zero sensor dimensions"
        );
        assert!(md.bits_per_sample > 0, "{label}: zero bit depth");
        // A profile edit and its subsequent render must identify the same
        // camera. Some files have no usable DCP characterization at all.
        if let Ok(input) = rpe_core::raw::dcp_input(path, &md) {
            let probed = rpe_core::raw::probe_dcp_input(path, 0).unwrap();
            assert_eq!(probed.unique_camera_model, input.unique_camera_model);
        }

        // 2. Frame count: every file reports at least one frame; a multi-frame
        //    roll (burst container) must also decode its *last* frame, the one
        //    a wrong frame→sample mapping would break first.
        let frames =
            frame_count(path).unwrap_or_else(|e| panic!("{label}: frame_count failed: {e}"));
        assert!(frames >= 1, "{label}: zero frames");
        if frames > 1 {
            decode_frame(path, frames - 1)
                .unwrap_or_else(|e| panic!("{label}: last roll frame failed: {e}"));
        }

        // 3. Full decode: `cpp` samples per photosite (1 for a true mosaic;
        //    3 for already-interpolated sRAW/linear files, which stay
        //    importable but not renderable).
        let raw = decode(path).unwrap_or_else(|e| panic!("{label}: decode failed: {e}"));
        assert_eq!(
            raw.samples.len(),
            raw.width * raw.height * md.cpp as usize,
            "{label}: sample count != width*height*cpp"
        );

        // A non-2×2 CFA (e.g. 6×6 X-Trans) means this file really exercised the
        // generalized demosaic — the thing synthetic ARW/Bayer tests can't cover.
        let (cw, ch) = md.cfa_dims();
        if md.is_renderable() && (cw, ch) != (2, 2) {
            non_bayer_verified = true;
        }

        // 4. Renderable mosaics must develop to a non-degenerate image (a broken
        //    CFA mapping or all-black decode would collapse to a single value).
        if md.is_renderable() {
            let renderer = CpuRenderer::default();
            let params = RenderParams::for_max_dim(&raw, 256);
            let out = renderer
                .render(&raw, &DevelopSettings::default(), &params)
                .unwrap_or_else(|e| panic!("{label}: render failed: {e}"));
            assert!(
                out.image.width > 0 && out.image.height > 0,
                "{label}: empty render"
            );

            let first = out.image.rgba.chunks_exact(4).next().unwrap();
            let uniform = out
                .image
                .rgba
                .chunks_exact(4)
                .all(|px| px[..3] == first[..3]);
            assert!(
                !uniform,
                "{label}: render is a single flat color (degenerate)"
            );
        }

        let cfa = if md.cfa_pattern.is_empty() {
            "linear".to_string()
        } else {
            format!("{} {cw}×{ch}", md.cfa_pattern)
        };
        let note = if md.is_renderable() {
            ""
        } else {
            " [preview-only]"
        };
        validated.push(format!(
            "{label}: {} {} — CFA {cfa}{note}",
            md.make.trim(),
            md.model.trim()
        ));
    }

    // Log exactly what was exercised, so a reviewer can see in CI which formats
    // (and which CFA layouts) were actually verified — not just that N passed.
    eprintln!("verified {} sample(s):", validated.len());
    for line in &validated {
        eprintln!("  {line}");
    }
    if !non_bayer_verified {
        eprintln!(
            "note: only 2×2 Bayer CFAs among the fixtures — add a non-Bayer sample \
             (e.g. a Fuji X-Trans RAF) to verify the generalized demosaic on real data."
        );
    }
}
