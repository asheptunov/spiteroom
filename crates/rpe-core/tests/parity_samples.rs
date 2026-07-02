//! Parity regression gate: scores the default render against the Lightroom
//! reference export and **ratchets** against `parity_baseline.json` (see
//! `docs/TESTING.md` for the gate's policy). `#[ignore]`d so a plain
//! `cargo test` stays light; skips without the `samples/` fixtures unless
//! `RPE_REQUIRE_SAMPLES` is set (as in CI). Run locally:
//!
//! ```text
//! cargo test -p rpe-core --test parity_samples -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;

use serde::Deserialize;

use rpe_core::render::Renderer;
use rpe_core::test_support::fixtures_or_skip;
use rpe_core::{CpuRenderer, DevelopSettings, ParityOptions, RenderParams};

/// Absolute slack on each metric before a change counts as a regression —
/// absorbs numeric jitter (e.g. a dependency update shifting JPEG decode or
/// resize rounding) without letting real regressions through.
const TOLERANCE: f32 = 0.05;

/// Committed per-sample baseline metrics (see `parity_baseline.json`).
#[derive(Deserialize)]
struct Baseline {
    delta_e_mean: f32,
    luma_rms: f32,
    chroma_rms: f32,
}

#[test]
#[ignore = "heavy full-res decode; needs samples/ fixtures (scripts/fetch-sample.sh)"]
fn defaults_render_parity_does_not_regress() {
    let Some(paths) =
        fixtures_or_skip(&["DSC00121.ARW", "DSC00121-lightroom-defaults-rendered.jpg"])
    else {
        return;
    };

    let decoded = rpe_core::decode(&paths[0]).expect("decode RAW");
    let out = CpuRenderer::default()
        .render(&decoded, &DevelopSettings::default(), &RenderParams::full())
        .expect("render");
    let ref_img = image::open(&paths[1]).expect("load reference").to_rgb8();

    let report = rpe_core::parity::compare(&out.image, &ref_img, &ParityOptions::default());
    println!("defaults parity vs Lightroom: {report:?}");

    let baselines: BTreeMap<String, Baseline> =
        serde_json::from_str(include_str!("parity_baseline.json"))
            .expect("parse parity_baseline.json");
    let base = baselines
        .get("DSC00121")
        .expect("DSC00121 entry in parity_baseline.json");

    let checks = [
        ("ΔE mean", report.delta_e_mean, base.delta_e_mean),
        ("tone (ΔL* RMS)", report.luma_rms, base.luma_rms),
        ("color (Δa*b* RMS)", report.chroma_rms, base.chroma_rms),
    ];
    for (name, actual, baseline) in checks {
        assert!(
            actual <= baseline + TOLERANCE,
            "{name} regressed: {actual:.4} vs baseline {baseline:.4} (tolerance +{TOLERANCE}). \
             If this trade-off is intentional, update tests/parity_baseline.json in the same PR."
        );
        if actual + TOLERANCE < baseline {
            println!(
                "{name} improved: {actual:.4} vs baseline {baseline:.4} — \
                 tighten tests/parity_baseline.json to ratchet the gain."
            );
        }
    }
}
