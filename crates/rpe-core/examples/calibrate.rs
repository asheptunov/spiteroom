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
    vec!["base", "chroma"]
}

/// One (settings, reference export) scoring pair.
struct Case {
    name: String,
    settings: DevelopSettings,
    reference: Reference,
}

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
