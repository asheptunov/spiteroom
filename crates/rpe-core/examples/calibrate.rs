//! Calibration fitter: fits [`rpe_core::Calibration`] constants against
//! Lightroom reference exports so our render at setting N matches Lightroom's
//! render at the same N (issue #39).
//!
//! ```text
//! cargo run --release -p rpe-core --example calibrate -- base [--full-res] [--samples DIR]
//! ```
//!
//! Each fit mode names a parameter subset and the `(DevelopSettings, reference
//! export)` cases it is scored against. The objective is the mean ΔE76 (see
//! [`rpe_core::parity`]) across the mode's cases, minimized with Nelder–Mead.
//! Renders use a downsampled preview (`--max-dim`, default 1024) — the parity
//! metric compares at 512px, so preview renders score within ~0.1 ΔE of
//! full-res ones at ~100× the speed. Validate the final constants with
//! `--full-res` before committing them into `Calibration::default`.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rpe_core::parity::Reference;
use rpe_core::render::Renderer;
use rpe_core::test_support;
use rpe_core::{
    decode, Calibration, CpuRenderer, DecodedRaw, DevelopSettings, ParityOptions, RenderParams,
};

/// The RAW everything is scored against.
const RAW_FIXTURE: &str = "DSC00121.ARW";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut samples = PathBuf::from("samples");
    let mut max_dim: usize = 1024;
    let mut full_res = false;
    let mut dump_diff: Option<PathBuf> = None;
    let mut modes: Vec<String> = Vec::new();
    while let Some(a) = args.first().cloned() {
        args.remove(0);
        match a.as_str() {
            "--samples" => samples = PathBuf::from(args.remove(0)),
            "--max-dim" => max_dim = args.remove(0).parse().expect("--max-dim N"),
            "--full-res" => full_res = true,
            "--dump-diff" => dump_diff = Some(PathBuf::from(args.remove(0))),
            "--help" | "-h" => {
                eprintln!(
                    "usage: calibrate [--samples DIR] [--max-dim N] [--full-res] \
                     [--dump-diff DIR] MODE..."
                );
                eprintln!("modes: {}", mode_names().join(", "));
                return;
            }
            m => modes.push(m.to_string()),
        }
    }
    if modes.is_empty() {
        eprintln!("no fit mode given; modes: {}", mode_names().join(", "));
        std::process::exit(2);
    }

    let raw_path = samples.join(RAW_FIXTURE);
    eprintln!("decoding {} ...", raw_path.display());
    let raw = decode(&raw_path).expect("decode RAW fixture");
    let wb = raw.metadata.wb_coeffs;
    let (t0, tint0) =
        rpe_core::color::estimate_temp_tint(&raw.metadata.color_matrix, [wb[0], wb[1], wb[2]]);
    eprintln!("as-shot temp/tint estimate: {t0:.0}K {tint0:+.1} (Lightroom reads 5500K +7)");
    let params = if full_res {
        RenderParams::full()
    } else {
        RenderParams::for_max_dim(&raw, max_dim)
    };

    let mut calib = Calibration::default();
    for mode in &modes {
        calib = run_mode(mode, &raw, &samples, &params, calib, dump_diff.as_deref());
    }
    println!("\n=== fitted calibration (paste into Calibration::default) ===");
    println!("{calib:#?}");
}

fn mode_names() -> Vec<&'static str> {
    vec![
        "report",
        "base",
        "chroma",
        "exposure",
        "contrast",
        "highlights",
        "shadows",
        "whites",
        "blacks",
        "saturation",
        "vibrance",
        "wb",
        "dehaze",
        "mono",
    ]
}

/// One (settings, reference export) scoring pair.
struct Case {
    name: String,
    settings: DevelopSettings,
    reference: Reference,
}

fn wb_settings(temp: f32, tint: f32) -> DevelopSettings {
    DevelopSettings {
        white_balance: rpe_core::WhiteBalance::Custom {
            temperature: temp,
            tint,
        },
        ..Default::default()
    }
}

/// The sweep cases for one named family — the shared table from
/// `test_support` (also used by the CI parity gate), loaded as references.
fn family_cases(samples: &Path, family: &str) -> Vec<Case> {
    let cases = test_support::lr_sweep_cases(Some(family));
    assert!(!cases.is_empty(), "unknown family '{family}'");
    cases
        .into_iter()
        .map(|(file, settings)| load_case(samples, &file, settings))
        .collect()
}

/// Every slider family that has sweep exports.
const ALL_FAMILIES: [&str; 12] = [
    "exposure",
    "contrast",
    "highlights",
    "shadows",
    "whites",
    "blacks",
    "vibrance",
    "saturation",
    "temp",
    "tint",
    "dehaze",
    "mono",
];

fn load_case(samples: &Path, file: &str, settings: DevelopSettings) -> Case {
    let path = samples.join(file);
    eprintln!("loading reference {} ...", path.display());
    let img = image::open(&path)
        .unwrap_or_else(|e| panic!("load {}: {e}", path.display()))
        .to_rgb8();
    Case {
        name: file.to_string(),
        settings,
        reference: Reference::new(&img, &ParityOptions::default()),
    }
}

/// Mean ΔE76 across the cases for one candidate calibration.
fn score(raw: &DecodedRaw, params: &RenderParams, cases: &[Case], calib: &Calibration) -> f32 {
    let renderer = CpuRenderer {
        calibration: calib.clone(),
        ..Default::default()
    };
    let mut sum = 0.0;
    for case in cases {
        let out = renderer
            .render(raw, &case.settings, params)
            .expect("render");
        sum += case.reference.score(&out.image).delta_e_mean;
    }
    sum / cases.len() as f32
}

/// Report each case's full metric split for a calibration, optionally writing
/// per-case ΔE heatmaps into `dump_diff`.
fn report(
    raw: &DecodedRaw,
    params: &RenderParams,
    cases: &[Case],
    calib: &Calibration,
    dump_diff: Option<&Path>,
) {
    let renderer = CpuRenderer {
        calibration: calib.clone(),
        ..Default::default()
    };
    for case in cases {
        let out = renderer
            .render(raw, &case.settings, params)
            .expect("render");
        let r = if let Some(dir) = dump_diff {
            let (r, diff) = case.reference.score_with_diff(&out.image);
            std::fs::create_dir_all(dir).expect("create dump-diff dir");
            let path = dir.join(format!("{}.diff.png", case.name));
            diff.save(&path).expect("write diff heatmap");
            r
        } else {
            case.reference.score(&out.image)
        };
        println!(
            "  {:44} ΔE mean {:5.2}  p95 {:5.2}  tone {:5.2}  chroma {:5.2}",
            case.name, r.delta_e_mean, r.delta_e_p95, r.luma_rms, r.chroma_rms
        );
    }
}

/// Run one named fit mode: build its cases + parameter encoding, minimize,
/// print before/after, and return the updated calibration.
fn run_mode(
    mode: &str,
    raw: &DecodedRaw,
    samples: &Path,
    params: &RenderParams,
    calib: Calibration,
    dump_diff: Option<&Path>,
) -> Calibration {
    // 'report' scores everything at the current calibration without fitting.
    if mode == "report" {
        println!("\n=== report: defaults + all slider sweeps at current calibration ===");
        let mut cases = vec![load_case(
            samples,
            "DSC00121-lightroom-defaults-rendered.jpg",
            DevelopSettings::default(),
        )];
        for family in ALL_FAMILIES {
            cases.extend(family_cases(samples, family));
        }
        report(raw, params, &cases, &calib, dump_diff);
        return calib;
    }

    let (cases, encode, decode_params): (Vec<Case>, Vec<f32>, Decoder) = match mode {
        // The base profile: everything a defaults render goes through —
        // baseline EV, the 6 interior base-curve knots, chroma gain, WB trim,
        // and the look matrix's 6 off-diagonals (diagonals keep rows at 1 so
        // neutrals stay neutral).
        "base" => {
            let cases = vec![load_case(
                samples,
                "DSC00121-lightroom-defaults-rendered.jpg",
                DevelopSettings::default(),
            )];
            let x0 = {
                let c = &calib;
                let m = &c.look_matrix;
                vec![
                    c.base_exposure_ev,
                    c.base_curve[1],
                    c.base_curve[2],
                    c.base_curve[3],
                    c.base_curve[4],
                    c.base_curve[5],
                    c.base_curve[6],
                    c.base_chroma,
                    c.wb_trim[0],
                    c.wb_trim[1],
                    m[0][1],
                    m[0][2],
                    m[1][0],
                    m[1][2],
                    m[2][0],
                    m[2][1],
                ]
            };
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.base_exposure_ev = x[0];
                c.base_curve = [0.0, x[1], x[2], x[3], x[4], x[5], x[6], 1.0];
                c.base_chroma = x[7];
                c.wb_trim = [x[8], x[9]];
                c.look_matrix = [
                    [1.0 - x[10] - x[11], x[10], x[11]],
                    [x[12], 1.0 - x[12] - x[13], x[13]],
                    [x[14], x[15], 1.0 - x[14] - x[15]],
                ];
                // Monotonicity penalty: a non-increasing knot sequence would
                // put tone reversals in the base curve; reject via cost.
                let penalty: f32 = c
                    .base_curve
                    .windows(2)
                    .map(|w| (w[0] - w[1]).max(0.0) * 100.0)
                    .sum();
                (c, penalty)
            });
            (cases, x0, dec)
        }
        // Exposure highlight shoulder (2 params: knee, softness), fit on the
        // EV sweep *plus* defaults (the shoulder is always on, so it must not
        // trade defaults parity for +EV parity).
        "exposure" => {
            let mut cases = family_cases(samples, "exposure");
            cases.push(load_case(
                samples,
                "DSC00121-lightroom-defaults-rendered.jpg",
                DevelopSettings::default(),
            ));
            let x0 = calib.exposure_shoulder.to_vec();
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.exposure_shoulder = [x[0].clamp(0.05, 1.0), x[1].max(0.0)];
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Contrast response scale [neg, pos].
        "contrast" => {
            let cases = family_cases(samples, "contrast");
            let x0 = calib.contrast_scale.to_vec();
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.contrast_scale = [x[0], x[1]];
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Highlights strength [neg, pos] + region window [lo, hi] + response
        // gamma.
        "highlights" => {
            let cases = family_cases(samples, "highlights");
            let mut x0 = [calib.highlights_strength, calib.highlights_window].concat();
            x0.push(calib.tone_gamma[0]);
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.highlights_strength = [x[0], x[1]];
                let (lo, hi) = (x[2].clamp(0.0, 0.95), x[3].clamp(0.05, 1.0));
                c.highlights_window = [lo.min(hi - 0.05), hi];
                c.tone_gamma[0] = x[4].clamp(0.2, 3.0);
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Shadows strength [neg, pos] + region window [lo, hi] + response
        // gamma.
        "shadows" => {
            let cases = family_cases(samples, "shadows");
            let mut x0 = [calib.shadows_strength, calib.shadows_window].concat();
            x0.push(calib.tone_gamma[1]);
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.shadows_strength = [x[0], x[1]];
                let (lo, hi) = (x[2].clamp(0.0, 0.95), x[3].clamp(0.05, 1.0));
                c.shadows_window = [lo.min(hi - 0.05), hi];
                c.tone_gamma[1] = x[4].clamp(0.2, 3.0);
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Whites / blacks level ranges [neg, pos] + response gamma.
        "whites" => {
            let cases = family_cases(samples, "whites");
            let mut x0 = calib.whites_range.to_vec();
            x0.push(calib.tone_gamma[2]);
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.whites_range = [x[0], x[1]];
                c.tone_gamma[2] = x[2].clamp(0.2, 3.0);
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        "blacks" => {
            let cases = family_cases(samples, "blacks");
            let mut x0 = calib.blacks_range.to_vec();
            x0.push(calib.tone_gamma[3]);
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.blacks_range = [x[0], x[1]];
                c.tone_gamma[3] = x[2].clamp(0.2, 3.0);
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Saturation response: per-sign scale + gamma.
        "saturation" => {
            let cases = family_cases(samples, "saturation");
            let x0 = [calib.saturation_scale, calib.saturation_gamma].concat();
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.saturation_scale = [x[0].max(0.0), x[1].max(0.0)];
                c.saturation_gamma = [x[2].clamp(0.2, 3.0), x[3].clamp(0.2, 3.0)];
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Vibrance response: per-sign scale, saturation-weight exponent, and
        // the gray-target lerp (luma → max channel).
        "vibrance" => {
            let cases = family_cases(samples, "vibrance");
            let mut x0 = calib.vibrance_scale.to_vec();
            x0.push(calib.vibrance_sat_weight);
            x0.push(calib.vibrance_luma_target);
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.vibrance_scale = [x[0].max(0.0), x[1].max(0.0)];
                c.vibrance_sat_weight = x[2].clamp(0.0, 4.0);
                c.vibrance_luma_target = x[3].clamp(0.0, 1.0);
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Custom-WB unit gains (temp in mired space, tint) and estimator-vs-
        // Lightroom label biases, fit over the temp + tint sweeps plus the
        // as-shot anchor (dialing Lightroom's as-shot temp/tint must
        // reproduce the defaults render).
        "wb" => {
            let mut cases = family_cases(samples, "temp");
            cases.extend(family_cases(samples, "tint"));
            cases.push(load_case(
                samples,
                "DSC00121-lightroom-defaults-rendered.jpg",
                wb_settings(
                    test_support::DSC00121_AS_SHOT.0,
                    test_support::DSC00121_AS_SHOT.1,
                ),
            ));
            // Seed the label biases from the known LR reading of this file so
            // the fit starts near the anchor-consistent solution.
            let wb = raw.metadata.wb_coeffs;
            let (t0, tint0) = rpe_core::color::estimate_temp_tint(
                &raw.metadata.color_matrix,
                [wb[0], wb[1], wb[2]],
            );
            let seed_temp_bias = if calib.wb_temp_bias_mired == 0.0 {
                1e6 / test_support::DSC00121_AS_SHOT.0 - 1e6 / t0
            } else {
                calib.wb_temp_bias_mired
            };
            let seed_tint_bias = if calib.wb_tint_bias == 0.0 {
                test_support::DSC00121_AS_SHOT.1 - tint0
            } else {
                calib.wb_tint_bias
            };
            let x0 = vec![
                calib.wb_temp_gain,
                calib.wb_tint_gain,
                seed_temp_bias,
                seed_tint_bias,
            ];
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.wb_temp_gain = x[0].clamp(0.05, 20.0);
                c.wb_tint_gain = x[1].clamp(0.05, 20.0);
                c.wb_temp_bias_mired = x[2];
                c.wb_tint_bias = x[3];
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Dehaze response: per-direction strength + chroma coupling.
        "dehaze" => {
            let cases = family_cases(samples, "dehaze");
            let mut x0 = calib.dehaze_strength.to_vec();
            x0.push(calib.dehaze_chroma);
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.dehaze_strength = [x[0].clamp(0.0, 0.9), x[1].clamp(0.0, 0.9)];
                c.dehaze_chroma = x[2].clamp(-2.0, 2.0);
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        // Monochrome profile: channel-mixer weights (b = 1 − r − g at use via
        // normalization) + exposure offset.
        "mono" => {
            let cases = family_cases(samples, "mono");
            let x0 = vec![
                calib.mono_weights[0],
                calib.mono_weights[1],
                calib.mono_weights[2],
                calib.mono_exposure_offset_ev,
            ];
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.mono_weights = [x[0].max(0.0), x[1].max(0.0), x[2].max(0.0)];
                c.mono_exposure_offset_ev = x[3].clamp(-2.0, 2.0);
                // Degenerate all-zero weights would divide by ~0 at use.
                let penalty = if x[0] + x[1] + x[2] < 0.05 {
                    100.0
                } else {
                    0.0
                };
                (c, penalty)
            });
            (cases, x0, dec)
        }
        // The base profile's chroma-by-luma curve (4 params), fit separately
        // after 'base' — stacked low-dimensional Nelder–Mead fits converge
        // better than one big joint fit.
        "chroma" => {
            let cases = vec![load_case(
                samples,
                "DSC00121-lightroom-defaults-rendered.jpg",
                DevelopSettings::default(),
            )];
            let x0 = calib.chroma_by_luma.to_vec();
            let dec: Decoder = Box::new(|x: &[f32], base: &Calibration| {
                let mut c = base.clone();
                c.chroma_by_luma = [x[0], x[1], x[2], x[3]];
                (c, 0.0)
            });
            (cases, x0, dec)
        }
        other => panic!(
            "unknown fit mode '{other}' (modes: {})",
            mode_names().join(", ")
        ),
    };

    println!("\n=== mode '{mode}': before ===");
    report(raw, params, &cases, &calib, None);

    let started = Instant::now();
    let objective = |x: &[f32]| -> f32 {
        let (c, penalty) = decode_params(x, &calib);
        score(raw, params, &cases, &c) + penalty
    };
    let best = nelder_mead(&objective, &encode, 1200, 1e-4);
    let (fitted, _) = decode_params(&best, &calib);
    println!(
        "\n=== mode '{mode}': after ({} evals, {:.1}s) ===",
        NM_EVALS.with(|e| *e.borrow()),
        started.elapsed().as_secs_f32()
    );
    report(raw, params, &cases, &fitted, dump_diff);
    fitted
}

type Decoder = Box<dyn Fn(&[f32], &Calibration) -> (Calibration, f32)>;

thread_local! {
    static NM_EVALS: std::cell::RefCell<usize> = const { std::cell::RefCell::new(0) };
}

/// Plain Nelder–Mead downhill simplex (reflection/expansion/contraction/
/// shrink) — small, dependency-free, and plenty for <20 smooth parameters.
fn nelder_mead(f: &dyn Fn(&[f32]) -> f32, x0: &[f32], max_iter: usize, tol: f32) -> Vec<f32> {
    NM_EVALS.with(|e| *e.borrow_mut() = 0);
    let eval = |x: &[f32]| -> f32 {
        NM_EVALS.with(|e| *e.borrow_mut() += 1);
        f(x)
    };
    let n = x0.len();
    // Initial simplex: x0 plus a per-axis step (5% of scale, min 0.02).
    let mut simplex: Vec<(Vec<f32>, f32)> = Vec::with_capacity(n + 1);
    simplex.push((x0.to_vec(), eval(x0)));
    for i in 0..n {
        let mut x = x0.to_vec();
        x[i] += (x[i].abs() * 0.05).max(0.02);
        let fx = eval(&x);
        simplex.push((x, fx));
    }

    for _ in 0..max_iter {
        simplex.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        if (simplex[n].1 - simplex[0].1).abs() < tol {
            break;
        }
        // Centroid of all but the worst.
        let centroid: Vec<f32> = (0..n)
            .map(|j| simplex[..n].iter().map(|(x, _)| x[j]).sum::<f32>() / n as f32)
            .collect();
        let worst = simplex[n].clone();
        let lerp = |t: f32| -> Vec<f32> {
            (0..n)
                .map(|j| centroid[j] + t * (worst.0[j] - centroid[j]))
                .collect()
        };
        let reflected = lerp(-1.0);
        let fr = eval(&reflected);
        if fr < simplex[0].1 {
            let expanded = lerp(-2.0);
            let fe = eval(&expanded);
            simplex[n] = if fe < fr {
                (expanded, fe)
            } else {
                (reflected, fr)
            };
        } else if fr < simplex[n - 1].1 {
            simplex[n] = (reflected, fr);
        } else {
            let contracted = if fr < worst.1 { lerp(-0.5) } else { lerp(0.5) };
            let fc = eval(&contracted);
            if fc < worst.1.min(fr) {
                simplex[n] = (contracted, fc);
            } else {
                // Shrink toward the best point.
                let best = simplex[0].0.clone();
                for entry in &mut simplex[1..] {
                    let x: Vec<f32> = (0..n)
                        .map(|j| best[j] + 0.5 * (entry.0[j] - best[j]))
                        .collect();
                    let fx = eval(&x);
                    *entry = (x, fx);
                }
            }
        }
    }
    simplex.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    simplex[0].0.clone()
}
