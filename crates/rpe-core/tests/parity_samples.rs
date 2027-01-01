//! Parity regression gate: scores renders against Lightroom reference exports
//! and **ratchets** against `parity_baseline.json` (see `docs/TESTING.md` for
//! the gate's policy).
//!
//! Two kinds of cases:
//!   * **defaults** — the full-res default render vs the full Lightroom
//!     defaults export (key `DSC00121`), the original gate;
//!   * **slider sweeps** — one render per Lightroom single-slider export
//!     (`test_support::lr_sweep_cases`), rendered at a 1024px preview (the
//!     metric compares at 512px; preview vs full-res scores agree to ~0.1 ΔE)
//!     and scored against the prepared reference fixtures.
//!
//! Sweep references resolve to the compact `.png` fixture (produced by
//! `examples/prep_reference.rs`, fetched in CI) and fall back to the original
//! full-res `.jpg` export when only that is present locally.
//!
//! `#[ignore]`d so a plain `cargo test` stays light; skips without the
//! `samples/` fixtures unless `RPE_REQUIRE_SAMPLES` is set (as in CI). Run:
//!
//! ```text
//! cargo test -p rpe-core --release --test parity_samples -- --ignored --nocapture
//! ```
//!
//! After an intentional rendering change, regenerate the baseline with
//! `RPE_UPDATE_BASELINE=1` (writes `tests/parity_baseline.json` in place) and
//! commit the diff.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use rpe_core::render::Renderer;
use rpe_core::test_support::{
    fixtures_or_skip, lr_sweep_cases, ratchet, samples_dir, samples_required, RatchetCheck,
    LR_DEFAULTS_REF,
};
use rpe_core::{CpuRenderer, DevelopSettings, ParityOptions, RenderParams};

/// Absolute slack on each metric before a change counts as a regression —
/// absorbs numeric jitter (dependency updates shifting JPEG decode or resize
/// rounding, platform float differences, and the jpg-vs-prepared-png fixture
/// difference) without letting real regressions through.
const TOLERANCE: f32 = 0.1;

/// Committed per-sample baseline metrics (see `parity_baseline.json`).
#[derive(Serialize, Deserialize)]
struct Baseline {
    delta_e_mean: f32,
    luma_rms: f32,
    chroma_rms: f32,
}

/// The sweep reference for `file` ("<stem>.jpg"): the compact prepared
/// `<stem>.png` fixture if present, else the original full-res export.
fn resolve_reference(file: &str) -> Option<PathBuf> {
    let dir = samples_dir();
    let png = dir.join(Path::new(file).with_extension("png"));
    if png.exists() {
        return Some(png);
    }
    let jpg = dir.join(file);
    jpg.exists().then_some(jpg)
}

#[test]
#[cfg_attr(
    not(all(target_os = "ios", target_abi = "sim")),
    ignore = "heavy full-res decode; needs samples/ fixtures (scripts/fetch-sample.sh)"
)]
fn parity_does_not_regress() {
    let Some(paths) = fixtures_or_skip(&["DSC00121.ARW", LR_DEFAULTS_REF]) else {
        return;
    };
    let decoded = rpe_core::decode(&paths[0]).expect("decode RAW");
    let renderer = CpuRenderer::default();
    let opts = ParityOptions::default();

    // (key, report) per scored case, in a stable order for regeneration.
    let mut results: Vec<(String, rpe_core::ParityReport)> = Vec::new();

    // Defaults: full-res render vs the full-res Lightroom export.
    let out = renderer
        .render(&decoded, &DevelopSettings::default(), &RenderParams::full())
        .expect("render defaults");
    let ref_img = image::open(&paths[1]).expect("load reference").to_rgb8();
    let report = rpe_core::parity::compare(&out.image, &ref_img, &opts);
    println!("defaults (full-res): {report:?}");
    results.push(("DSC00121".to_string(), report));

    // Slider sweeps: preview renders vs the prepared references. All sweep cases
    // share the same RAW + 1024px standard demosaic head, so compute it once
    // and run the settings-dependent tail per case (byte-identical to calling
    // `render`, without re-demosaicking the 50MP sensor ~60 times).
    let sweep_params = RenderParams::for_max_dim(&decoded, 1024);
    let sweep_head = renderer
        .working_image(&decoded, &sweep_params, None)
        .expect("build sweep working image");
    let mut missing: Vec<String> = Vec::new();
    let mut present_cases: Vec<(String, PathBuf, DevelopSettings)> = Vec::new();
    for (file, settings) in lr_sweep_cases(None) {
        let Some(ref_path) = resolve_reference(&file) else {
            missing.push(file);
            continue;
        };
        let stem = file.trim_end_matches(".jpg").to_string();
        present_cases.push((stem, ref_path, settings));
    }
    let sweep_results: Vec<(String, rpe_core::ParityReport)> = present_cases
        .into_par_iter()
        .map(|(stem, ref_path, settings)| {
            let out = renderer
                .render_working(&sweep_head, &decoded, &settings, None)
                .expect("render sweep case");
            let ref_img = image::open(&ref_path).expect("load reference").to_rgb8();
            let report = rpe_core::parity::compare(&out, &ref_img, &opts);
            (stem, report)
        })
        .collect();
    for (stem, report) in sweep_results {
        println!(
            "{stem}: ΔE mean {:.3} tone {:.3} chroma {:.3}",
            report.delta_e_mean, report.luma_rms, report.chroma_rms
        );
        results.push((stem, report));
    }
    // Like fixtures_or_skip: in CI a missing sweep fixture must fail loudly,
    // locally it just narrows the gate to what's present.
    if !missing.is_empty() {
        eprintln!("missing sweep references (skipped): {missing:?}");
        assert!(!samples_required(), "Required sweep fixtures are missing");
    }

    let baseline_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity_baseline.json");
    if !cfg!(all(target_os = "ios", target_abi = "sim"))
        && std::env::var_os("RPE_UPDATE_BASELINE").is_some()
    {
        let map: BTreeMap<String, Baseline> = results
            .iter()
            .map(|(k, r)| {
                (
                    k.clone(),
                    Baseline {
                        delta_e_mean: round2(r.delta_e_mean),
                        luma_rms: round2(r.luma_rms),
                        chroma_rms: round2(r.chroma_rms),
                    },
                )
            })
            .collect();
        let json = serde_json::to_string_pretty(&map).unwrap();
        std::fs::write(&baseline_path, json + "\n").expect("write parity_baseline.json");
        println!(
            "wrote {} entries to {}",
            results.len(),
            baseline_path.display()
        );
        return;
    }

    let baselines: BTreeMap<String, Baseline> =
        serde_json::from_str(include_str!("parity_baseline.json"))
            .expect("parse parity_baseline.json");
    let mut failures: Vec<String> = Vec::new();
    for (key, report) in &results {
        let Some(base) = baselines.get(key) else {
            failures.push(format!(
                "{key}: no baseline entry — add one (RPE_UPDATE_BASELINE=1)"
            ));
            continue;
        };
        let check = |name, actual, baseline| RatchetCheck {
            name,
            actual,
            baseline,
            tolerance: TOLERANCE,
            higher_is_worse: true,
        };
        ratchet(
            key,
            &[
                check("ΔE mean", report.delta_e_mean, base.delta_e_mean),
                check("tone (ΔL* RMS)", report.luma_rms, base.luma_rms),
                check("color (Δa*b* RMS)", report.chroma_rms, base.chroma_rms),
            ],
            &mut failures,
        );
    }
    assert!(
        failures.is_empty(),
        "parity regressed on {} case(s). If the trade-off is intentional, regenerate \
         tests/parity_baseline.json (RPE_UPDATE_BASELINE=1) in the same PR.\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}
