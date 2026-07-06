//! Micro-detail regression gate: scores full-resolution crops against the
//! Lightroom exports with `rpe_core::micro` and **ratchets** against
//! `micro_baseline.json` — the companion to `parity_samples.rs` for the
//! artifacts its resizing metric can't see (noise, false color, sharpness;
//! see #89).
//!
//! Per crop of `test_support::MICRO_CROPS`, four ratcheted metrics:
//!   * `delta_e_mean` — 1:1 crop ΔE vs the export (upper bound; a looser
//!     tolerance than the parity gate, per-pixel comparison is jitterier);
//!   * `chroma_noise`, `false_color` — no-reference artifact scores (upper);
//!   * `luma_acutance` — micro-contrast, ratcheted as a **lower** bound so
//!     denoising can't buy its wins by blurring luma.
//!
//! `#[ignore]`d, fixture-gated like the parity gate. Run:
//!
//! ```text
//! cargo test -p rpe-core --release --test micro_samples -- --ignored --nocapture
//! ```
//!
//! After an intentional rendering change, regenerate with
//! `RPE_UPDATE_BASELINE=1` and commit the diff.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use rpe_core::render::Renderer;
use rpe_core::test_support::{fixtures_or_skip, ratchet, MicroCrop, RatchetCheck, MICRO_CROPS};
use rpe_core::{micro, CpuRenderer, DevelopSettings, Orientation, RenderParams};

/// Slack on the no-reference metrics (and, negated, on `luma_acutance`).
const TOLERANCE: f32 = 0.1;
/// Slack on the 1:1 crop ΔE: per-pixel comparison against a JPEG export
/// jitters more than the parity gate's resized metric.
const DE_TOLERANCE: f32 = 0.3;
/// How far (±px) to search for the export's true crop origin — absorbs the
/// small rigid offset between our roi framing and Lightroom's.
const REGISTER_SEARCH: u32 = 3;

/// Committed per-crop baseline metrics (see `micro_baseline.json`).
#[derive(Serialize, Deserialize)]
struct Baseline {
    delta_e_mean: f32,
    chroma_noise: f32,
    false_color: f32,
    luma_acutance: f32,
}

#[test]
#[ignore = "heavy full-res decode; needs samples/ fixtures (scripts/fetch-sample.sh)"]
fn micro_detail_does_not_regress() {
    let renderer = CpuRenderer::default();
    let mut results: Vec<(String, Baseline)> = Vec::new();

    // Group crops by photo so each RAW decodes and each export loads once.
    let mut by_photo: BTreeMap<(&str, &str), Vec<&MicroCrop>> = BTreeMap::new();
    for crop in MICRO_CROPS {
        by_photo
            .entry((crop.raw, crop.reference))
            .or_default()
            .push(crop);
    }
    for ((raw_name, ref_name), crops) in by_photo {
        // Missing fixtures skip this photo's crops (panics under
        // RPE_REQUIRE_SAMPLES) — same contract as the parity gate.
        let Some(paths) = fixtures_or_skip(&[raw_name, ref_name]) else {
            continue;
        };
        let decoded = rpe_core::decode(&paths[0]).expect("decode RAW");
        assert_eq!(
            decoded.metadata.orientation,
            Orientation::Normal,
            "{raw_name}: MICRO_CROPS rects assume an upright fixture; a rotated \
             one needs the rect mapped through its orientation"
        );
        let reference = image::open(&paths[1]).expect("load reference").to_rgb8();
        for crop in crops {
            let (x, y, w, h) = crop.rect;
            let out = renderer
                .render(
                    &decoded,
                    &DevelopSettings::default(),
                    &RenderParams::for_region(x as usize, y as usize, w as usize, h as usize),
                )
                .expect("render region");
            let origin = micro::register_origin(&out.image, &reference, (x, y), REGISTER_SEARCH);
            let par = micro::compare_crop(&out.image, &reference, origin);
            let ours = micro::measure(&out.image);
            let theirs = micro::measure_reference(
                &image::imageops::crop_imm(&reference, origin.0, origin.1, w, h).to_image(),
            );
            println!(
                "{}: ΔE mean {:.3} @{origin:?} | noise {:.3} (LR {:.3}) false-color {:.3} \
                 (LR {:.3}) acutance {:.3} (LR {:.3})",
                crop.key,
                par.delta_e_mean,
                ours.chroma_noise,
                theirs.chroma_noise,
                ours.false_color,
                theirs.false_color,
                ours.luma_acutance,
                theirs.luma_acutance,
            );
            results.push((
                crop.key.to_string(),
                Baseline {
                    delta_e_mean: round2(par.delta_e_mean),
                    chroma_noise: round2(ours.chroma_noise),
                    false_color: round2(ours.false_color),
                    luma_acutance: round2(ours.luma_acutance),
                },
            ));
        }
    }
    if results.is_empty() {
        eprintln!("skipping: no micro-detail fixtures present");
        return;
    }

    let baseline_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/micro_baseline.json");
    if std::env::var_os("RPE_UPDATE_BASELINE").is_some() {
        let map: BTreeMap<String, Baseline> = results.into_iter().collect();
        let json = serde_json::to_string_pretty(&map).unwrap();
        std::fs::write(&baseline_path, json + "\n").expect("write micro_baseline.json");
        println!("wrote {} entries to {}", map.len(), baseline_path.display());
        return;
    }

    let baselines: BTreeMap<String, Baseline> =
        serde_json::from_str(include_str!("micro_baseline.json"))
            .expect("parse micro_baseline.json");
    let mut failures: Vec<String> = Vec::new();
    for (key, actual) in &results {
        let Some(base) = baselines.get(key) else {
            failures.push(format!(
                "{key}: no baseline entry — add one (RPE_UPDATE_BASELINE=1)"
            ));
            continue;
        };
        let check = |name, actual, baseline, tolerance, higher_is_worse| RatchetCheck {
            name,
            actual,
            baseline,
            tolerance,
            higher_is_worse,
        };
        ratchet(
            key,
            &[
                check(
                    "crop ΔE mean",
                    actual.delta_e_mean,
                    base.delta_e_mean,
                    DE_TOLERANCE,
                    true,
                ),
                check(
                    "chroma noise",
                    actual.chroma_noise,
                    base.chroma_noise,
                    TOLERANCE,
                    true,
                ),
                check(
                    "false color",
                    actual.false_color,
                    base.false_color,
                    TOLERANCE,
                    true,
                ),
                // Lower bound: denoising can't pay for wins by blurring luma.
                check(
                    "luma acutance",
                    actual.luma_acutance,
                    base.luma_acutance,
                    TOLERANCE,
                    false,
                ),
            ],
            &mut failures,
        );
    }
    assert!(
        failures.is_empty(),
        "micro-detail regressed on {} case(s). If the trade-off is intentional, regenerate \
         tests/micro_baseline.json (RPE_UPDATE_BASELINE=1) in the same PR.\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}
