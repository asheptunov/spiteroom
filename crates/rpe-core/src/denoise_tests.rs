use super::*;

#[test]
fn clipped_background_does_not_color_thin_neutral_detail() {
    let c = Calibration::default();
    let wb = [2., 1.5];
    let gray = |l: f32| [l / wb[0], l, l / wb[1]];
    let strand = gray(0.12);
    // A narrow dark line on a clipped background. A quarter-size
    // sample averages four columns. Even where the line crosses a block,
    // that block is far brighter than the actual pixel on the line.
    for width in 1..=3 {
        let p = planes((3, 7, 72, 40), wb, &c, |x, _| {
            let t = if x == 35 { width as f32 / 4. } else { 0. };
            std::array::from_fn(|i| 1. + t * (strand[i] - 1.))
        });
        for amount in [10., 25., 60., 100.] {
            let old = DenoiseApply::prepare(&p, amount, 0., &c, None).unwrap();
            let legacy = old.apply_relative(32, 16, strand);
            assert!((legacy[1] - strand[1]).abs() > 0.01);
            let baseline = old
                .protect_color_edges(Some(100))
                .apply_relative(32, 16, strand);
            let mut recipe = crate::DevelopSettings {
                process_version: crate::ProcessVersion::V2,
                v2_minor: crate::V2Minor::LATEST,
                ..Default::default()
            };
            for local in [None, Some(amount)] {
                let render = |s: &crate::DevelopSettings| {
                    DenoiseApply::prepare(&p, amount, 0., &c, None)
                        .unwrap()
                        .tune_color(Some(100), ChromaTuning::new(s, local), &c, None)
                        .unwrap()
                };
                recipe.protect_color_fringes = false;
                recipe.preserve_point_colors = false;
                assert_eq!(render(&recipe).apply_relative(32, 16, strand), baseline);
                recipe.mark_color_nr_edit();
                let guarded = render(&recipe);
                for x in 32..32 + width {
                    let [r, g, b] = guarded.apply_relative(x, 16, strand);
                    let (rn, bn) = (r * wb[0], b * wb[1]);
                    assert!((rn + 2. * g + bn - 4. * strand[1]).abs() < 1e-6);
                    assert!((rn - g).abs().max((bn - g).abs()) < 0.01);
                }
            }
        }
    }
}

#[test]
fn warm_bright_edges_do_not_tint_a_dark_background() {
    let calibration = Calibration::default();
    let light = [0.76, 0.55, 0.34];
    let dark = [0.021, 0.035, 0.019];
    for edge in 47..51 {
        // Vary the edge phase within the four-pixel sampling grid and let
        // the straddling block contain a true mixture of the two surfaces.
        let p = planes((3, 7, 96, 44), [1., 1.], &calibration, |x, _| {
            let t = (edge as f32 - (x - 3) as f32).clamp(0., 4.) * 0.25;
            std::array::from_fn(|i| dark[i] + (light[i] - dark[i]) * t)
        });
        for amount in [20., 40., 60., 100.] {
            let old = DenoiseApply::prepare(&p, amount, 0., &calibration, None).unwrap();
            let new = DenoiseApply::prepare(&p, amount, 0., &calibration, None)
                .unwrap()
                .protect_color_edges(Some(125));
            let spill = |pass: &DenoiseApply<'_>| {
                (edge..edge + 7)
                    .map(|x| {
                        let out = pass.apply_relative(x, 20, dark);
                        (out[0] - out[1] - (dark[0] - dark[1])).abs()
                    })
                    .sum::<f32>()
            };
            let (before, after) = (spill(&old), spill(&new));
            let out = new.apply_relative(edge, 20, dark);
            assert!((out[0] + 2. * out[1] + out[2] - 0.11).abs() < 1e-5);
            assert!(before > 0.005, "edge {edge} amount {amount}: {before}");
            assert!(
                after < before * 0.3,
                "edge {edge} amount {amount}: {before} -> {after}"
            );
            // The color line comes from neighboring blocks. A single speck
            // on the dark side must not survive the reconstruction.
            if amount >= 60. {
                let repaired = new.apply_relative(edge, 20, [0.035, 0.035, 0.005]);
                assert!((repaired[0] - dark[0]).abs() < 0.003);
            }
        }
    }
}

#[test]
fn broad_chroma_smoothing_does_not_extend_a_halo_or_restore_single_specks() {
    let c = Calibration::default();
    let field = |x: usize| {
        if x < 128 {
            [0.7, 0.5, 0.3]
        } else {
            [0.3, 0.5, 0.7]
        }
    };
    let p = planes((0, 0, 256, 40), [1., 1.], &c, |x, _| field(x));
    for color in [25., 60., 100.] {
        let baseline = DenoiseApply::prepare(&p, color, 0., &c, None)
            .unwrap()
            .protect_color_edges(Some(125));
        for detail in [0., 50., 100.] {
            let s = crate::DevelopSettings {
                process_version: crate::ProcessVersion::V2,
                v2_minor: crate::V2Minor::LATEST,
                color_detail: detail,
                color_smoothness: 100.,
                ..Default::default()
            };
            let trial = DenoiseApply::prepare(&p, color, 0., &c, None)
                .unwrap()
                .tune_color(Some(125), ChromaTuning::new(&s, None), &c, None)
                .unwrap();
            for x in 0..256 {
                let reference = field(x);
                let before = baseline.apply_relative(x, 20, reference);
                let after = trial.apply_relative(x, 20, reference);
                assert!(
                    (after[0] - reference[0]).abs() <= (before[0] - reference[0]).abs() + 1e-5,
                    "x={x}, color={color}, detail={detail}"
                );
                assert!((after[0] + 2. * after[1] + after[2] - 2.).abs() < 1e-5);
            }
            let speck = trial.apply_relative(0, 20, [0.4, 0.5, 0.6]);
            assert!((speck[0] - field(0)[0]).abs() < 1e-5);
        }
    }
}

#[test]
fn chroma_guard_rejects_the_wrong_side_of_equal_brightness_edges() {
    let c = Calibration::default();
    let left = [0.35, 0.5, 0.3];
    let right = [0.15, 0.5, 0.7];
    // With WB applied both sides have identical luma (0.5).
    for edge in [31, 32, 33, 34] {
        let p = planes((3, 7, 64, 40), [2., 1.], &c, |x, _| {
            if x - 3 < edge {
                left
            } else {
                right
            }
        });
        for color in [25., 60., 100.] {
            let old = DenoiseApply::prepare(&p, color, 0., &c, None).unwrap();
            let new = DenoiseApply::prepare(&p, color, 0., &c, None)
                .unwrap()
                .protect_color_edges(Some(125));
            for (x, input) in [(edge - 1, left), (edge, right)] {
                let before = old.apply_relative(x, 20, input);
                let after = new.apply_relative(x, 20, input);
                assert!((before[2] - input[2]).abs() > 0.05);
                assert!((after[2] - input[2]).abs() < 1e-5, "{after:?} vs {input:?}");
                assert!((after[0] - input[0]).abs() < 1e-5);
                assert!((after[1] - input[1]).abs() < 1e-5);
            }
        }
    }
}

#[test]
fn chroma_guard_still_removes_an_isolated_speck_and_keeps_neutrals() {
    let c = Calibration::default();
    let p = planes((0, 0, 64, 40), [1., 1.], &c, |_, _| [0.4; 3]);
    let pass = DenoiseApply::prepare(&p, 60., 0., &c, None)
        .unwrap()
        .protect_color_edges(None);
    for (x, y) in [(0, 0), (32, 17), (63, 39)] {
        for input in [[0.4; 3], [0.3, 0.4, 0.5], [0.55, 0.4, 0.25]] {
            let fixed = pass.apply_relative(x, y, input);
            assert!(fixed.iter().all(|v| (v - 0.4).abs() < 1e-6));
        }
    }
}

#[test]
fn chroma_guard_preserves_flat_field_noise_reduction_at_high_iso() {
    let c = Calibration::default();
    let data = noise(480, 96 * 96, 0.04);
    let p = planes((0, 0, 96, 96), [1., 1.], &c, |x, y| {
        let e = data[y * 96 + x] / 3.;
        [0.22 + e, 0.22, 0.22 - e]
    });
    let pass = DenoiseApply::prepare(&p, 60., 0., &c, None)
        .unwrap()
        .protect_color_edges(Some(6400));
    let corrected: Vec<_> = data
        .iter()
        .enumerate()
        .map(|(i, &e)| {
            let rgb = pass.apply_relative(i % 96, i / 96, [0.22 + e, 0.22, 0.22 - e]);
            let y = (rgb[0] + 2. * rgb[1] + rgb[2]) / 4.;
            assert!((y - 0.22).abs() < 1e-6);
            rgb[0] - y
        })
        .collect();
    assert!(variance(&corrected) < variance(&data) * 0.02);
}

/// Deterministic noise in [-amp, amp] (LCG; no RNG dependency).
fn noise(seed: u32, n: usize, amp: f32) -> Vec<f32> {
    let mut state = seed;
    (0..n)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            ((state >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0) * amp
        })
        .collect()
}

fn variance(v: &[f32]) -> f32 {
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32
}

fn planes(
    roi: (usize, usize, usize, usize),
    wb: [f32; 2],
    calib: &Calibration,
    sample: impl Fn(usize, usize) -> [f32; 3] + Sync,
) -> DenoisePlanes {
    DenoisePlanes::build(roi, wb, calib, sample, None).expect("not cancelled")
}

#[test]
fn box_blur_keeps_constants_exactly_including_borders() {
    let src = vec![0.7f32; 12 * 9];
    for (i, v) in box_blur(&src, 12, 9, 3, None).unwrap().iter().enumerate() {
        assert!((v - 0.7).abs() < 1e-6, "pixel {i}: {v}");
    }
}

#[test]
fn box_blur_averages_a_known_window() {
    // Single bright pixel: after radius-1 blur its 3×3 neighborhood holds
    // 1/9 each (interior), and mass is conserved up to border clamping.
    let (w, h) = (7, 7);
    let mut src = vec![0.0f32; w * h];
    src[3 * w + 3] = 9.0;
    let out = box_blur(&src, w, h, 1, None).unwrap();
    for dy in -1..=1i32 {
        for dx in -1..=1i32 {
            let i = ((3 + dy) * w as i32 + 3 + dx) as usize;
            assert!((out[i] - 1.0).abs() < 1e-6, "at {dx},{dy}: {}", out[i]);
        }
    }
    assert_eq!(out[0], 0.0);
}

#[test]
fn guided_filter_flattens_noise_on_a_flat_guide() {
    // Flat guide ⇒ a ≈ 0 everywhere ⇒ output collapses to window means.
    let (w, h) = (32, 32);
    let guide = vec![0.5f32; w * h];
    let src = noise(1, w * h, 0.2);
    let out = guided_filter(&guide, &src, w, h, 2, 1e-3, None).unwrap();
    assert!(
        variance(&out) < variance(&src) / 10.0,
        "variance {} vs {}",
        variance(&out),
        variance(&src)
    );
}

#[test]
fn guided_filter_keeps_edges_the_guide_can_see() {
    // A step present in both guide and src survives; compare the two
    // sides' means after filtering.
    let (w, h) = (32, 32);
    let step = |i: usize| if i % w < 16 { 0.2f32 } else { 0.8 };
    let guide: Vec<f32> = (0..w * h).map(step).collect();
    let src = guide.clone();
    let out = guided_filter(&guide, &src, w, h, 2, 1e-4, None).unwrap();
    let left: f32 = (0..h).map(|y| out[y * w + 4]).sum::<f32>() / h as f32;
    let right: f32 = (0..h).map(|y| out[y * w + 27]).sum::<f32>() / h as f32;
    assert!(
        (left - 0.2).abs() < 0.02 && (right - 0.8).abs() < 0.02,
        "edge washed out: left {left}, right {right}"
    );
}

#[test]
fn chroma_nr_flattens_chroma_speckle_but_not_luma() {
    // Synthetic sampler: flat gray + per-site chroma speckle (R up, B
    // down). Full NR must pull chroma back to ~neutral while apply()
    // preserves the pixel's own luma exactly.
    let n = noise(7, 64 * 64, 0.1);
    let sample = |x: usize, y: usize| -> [f32; 3] {
        let s = n[(y % 64) * 64 + (x % 64)];
        [0.5 + s, 0.5, 0.5 - s]
    };
    let calib = Calibration {
        chroma_nr_strength: 1.0,
        ..Default::default()
    };
    let planes = planes((0, 0, 256, 256), [1.0, 1.0], &calib, sample);
    let nr = DenoiseApply::prepare(&planes, 25.0, 0.0, &calib, None).unwrap();
    let mut spread = 0.0f32;
    for y in (8..248).step_by(7) {
        for x in (8..248).step_by(7) {
            let cam = sample(x, y);
            let out = nr.apply(x, y, cam);
            // Luma preserved exactly (chroma-only pass).
            let y_in = (cam[0] + 2.0 * cam[1] + cam[2]) / 4.0;
            let y_out = (out[0] + 2.0 * out[1] + out[2]) / 4.0;
            assert!((y_in - y_out).abs() < 1e-5, "luma moved: {y_in} → {y_out}");
            spread = spread.max((out[0] - out[2]).abs());
        }
    }
    // Speckle amplitude 0.2 in R−B terms; smoothed chroma should cut the
    // worst-case spread far below the input's.
    assert!(spread < 0.05, "chroma speckle survived: spread {spread}");
}

#[test]
fn signed_color_blends_negative_samples_from_black_toward_the_filtered_endpoint() {
    let calib = Calibration::default();
    let guide = planes((0, 0, 64, 64), [1.; 2], &calib, |_, _| [0.; 3]);
    let sample = [-0.125; 3];
    let color = |amount| DenoiseApply::prepare(&guide, amount, 0., &calib, None).unwrap();
    assert_eq!(color(25.).apply(15, 15, sample), [0.; 3]);
    for blend in [0.25, 0.5, 1.] {
        let mut full = color(25.);
        full.blend_signed_color(blend);
        let signed = full.apply(15, 15, sample);
        // A -0.25 residual gives a +0.125 target after denoising.
        assert_eq!(signed.map(|p| p + 0.25 * blend), [0.125 * blend; 3]);
        let mut half = color(12.5);
        half.blend_signed_color(blend);
        assert_eq!(half.apply(15, 15, sample), [-0.0625 * (1. + blend); 3]);
    }
}

#[test]
fn zero_calibration_strength_disables_color_at_every_amount() {
    let calib = Calibration {
        chroma_nr_strength: 0.0,
        ..Default::default()
    };
    let planes = planes((0, 0, 64, 64), [1.0, 1.0], &calib, |x, _| {
        [0.4 + (x % 3) as f32 * 0.1, 0.5, 0.6]
    });
    let source = [0.3, 0.5, 0.7];
    for amount in [0.0, 25.0, 100.0] {
        let nr = DenoiseApply::prepare(&planes, amount, 0.0, &calib, None).unwrap();
        assert_eq!(nr.apply(17, 21, source), source);
    }
}

#[test]
fn as_shot_weighting_treats_gray_objects_as_neutral() {
    // A gray object under as-shot gains (2.0, 1.5) produces camera RGB
    // (v/2, v, v/1.5) — the same noisy v in every channel, pure luma.
    // In the neutralized space that's chroma-zero everywhere, so the pass
    // must return the pixel exactly (luma noise is not its business).
    // Without the weighting this very field misfiles as chroma noise.
    let n = noise(3, 64 * 64, 0.1);
    let wb = [2.0f32, 1.5];
    let sample = move |x: usize, y: usize| -> [f32; 3] {
        let v = 0.5 + n[(y % 64) * 64 + (x % 64)];
        [v / wb[0], v, v / wb[1]]
    };
    let calib = Calibration {
        chroma_nr_strength: 1.0,
        ..Default::default()
    };
    let planes = planes((0, 0, 256, 256), wb, &calib, &sample);
    let nr = DenoiseApply::prepare(&planes, 25.0, 0.0, &calib, None).unwrap();
    for y in (5..250).step_by(11) {
        for x in (5..250).step_by(11) {
            let cam = sample(x, y);
            let out = nr.apply(x, y, cam);
            for ch in 0..3 {
                assert!(
                    (out[ch] - cam[ch]).abs() < 1e-5,
                    "gray pixel moved at ({x},{y}) ch{ch}: {} → {}",
                    cam[ch],
                    out[ch]
                );
            }
        }
    }
}

#[test]
fn color_zero_bypasses_and_25_matches_the_legacy_formula_exactly() {
    let sample = |x: usize, y: usize| {
        let n = ((x * 37 + y * 61 + x * y * 7) % 101) as f32 / 1000.0 - 0.05;
        [0.45 + n, 0.5, 0.55 - n]
    };
    let calib = Calibration::default();
    let planes = planes((0, 0, 128, 128), [1.3, 1.1], &calib, sample);
    let source = sample(43, 57);

    let off = DenoiseApply::prepare(&planes, 0.0, 0.0, &calib, None).unwrap();
    assert_eq!(off.apply(43, 57, source), source);

    let [cr, cb] = planes.sample_planes([&planes.default_cr, &planes.default_cb], 43, 57);
    let (rn, bn) = (source[0] * planes.wb[0], source[2] * planes.wb[1]);
    let y = (rn + 2.0 * source[1] + bn) / 4.0;
    let target = [
        (y + cr) / planes.wb[0],
        y - (cr + cb) / 2.0,
        (y + cb) / planes.wb[1],
    ];
    let s = calib.chroma_nr_strength.clamp(0.0, 1.0);
    let legacy = [
        (source[0] + (target[0] - source[0]) * s).max(0.0),
        (source[1] + (target[1] - source[1]) * s).max(0.0),
        (source[2] + (target[2] - source[2]) * s).max(0.0),
    ];
    let default = DenoiseApply::prepare(&planes, 25.0, 0.0, &calib, None).unwrap();
    assert_eq!(default.apply(43, 57, source), legacy);
}

#[test]
fn color_variance_is_monotonic_and_stronger_transition_is_continuous() {
    let n = noise(19, 256 * 256, 0.12);
    let sample = |x: usize, y: usize| {
        let s = n[(y % 256) * 256 + (x % 256)];
        [0.5 + s, 0.5, 0.5 - s]
    };
    let calib = Calibration::default();
    let planes = planes((0, 0, 256, 256), [1.0, 1.0], &calib, sample);
    let chroma = |amount: f32| {
        let pass = DenoiseApply::prepare(&planes, amount, 0.0, &calib, None).unwrap();
        let mut values = Vec::new();
        for y in (7..249).step_by(5) {
            for x in (7..249).step_by(5) {
                let out = pass.apply(x, y, sample(x, y));
                values.push(out[0] - out[2]);
            }
        }
        values
    };
    let at_0 = chroma(0.0);
    let at_25 = chroma(25.0);
    let at_100 = chroma(100.0);
    assert!(variance(&at_100) <= variance(&at_25));
    assert!(variance(&at_25) <= variance(&at_0));
    assert_ne!(at_100, at_25, "amounts above 25 must keep changing output");

    let just_above = chroma(25.0001);
    let max_jump = at_25
        .iter()
        .zip(just_above)
        .map(|(&a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_jump < 1e-5,
        "25-to-stronger transition jumped by {max_jump}"
    );
}

#[test]
fn luminance_amount_reduces_brightness_variance_and_preserves_chroma() {
    let n = noise(23, 256 * 256, 0.006);
    let wb = [1.8, 1.35];
    let (cr, cb) = (0.06f32, -0.03f32);
    let sample = |x: usize, y: usize| {
        let yv = 0.5 + n[(y % 256) * 256 + (x % 256)];
        [(yv + cr) / wb[0], yv - (cr + cb) / 2.0, (yv + cb) / wb[1]]
    };
    let calib = Calibration::default();
    let planes = planes((0, 0, 256, 256), wb, &calib, sample);
    let stats = |amount: f32| {
        let pass = DenoiseApply::prepare(&planes, 0.0, amount, &calib, None).unwrap();
        let mut ys = Vec::new();
        let mut max_chroma_error = 0.0f32;
        for y in (7..249).step_by(5) {
            for x in (7..249).step_by(5) {
                let out = pass.apply(x, y, sample(x, y));
                let (rn, bn) = (out[0] * wb[0], out[2] * wb[1]);
                let yo = (rn + 2.0 * out[1] + bn) / 4.0;
                ys.push(yo);
                max_chroma_error = max_chroma_error
                    .max(((rn - yo) - cr).abs())
                    .max(((bn - yo) - cb).abs());
            }
        }
        (variance(&ys), max_chroma_error)
    };
    let (v0, _) = stats(0.0);
    let (v50, _) = stats(50.0);
    let (v100, chroma_error) = stats(100.0);
    assert!(v100 <= v50 && v50 <= v0, "{v100} <= {v50} <= {v0}");
    assert!(
        chroma_error < 1e-5,
        "luma NR moved chroma by {chroma_error}"
    );
}

#[test]
fn render_boundary_clamps_amounts_and_uses_nonfinite_fallbacks() {
    assert_eq!(effective_color_amount(-1.0), 0.0);
    assert_eq!(effective_color_amount(101.0), 100.0);
    assert_eq!(effective_color_amount(f32::NAN), 25.0);
    assert_eq!(effective_color_amount(f32::INFINITY), 25.0);
    assert_eq!(effective_luma_amount(-1.0), 0.0);
    assert_eq!(effective_luma_amount(101.0), 100.0);
    assert_eq!(effective_luma_amount(f32::NAN), 0.0);
    assert_eq!(effective_luma_amount(f32::NEG_INFINITY), 0.0);
}

#[test]
fn cancellation_aborts_plane_and_extra_tail_filtering() {
    let calib = Calibration::default();
    let stopped = AtomicBool::new(true);
    assert!(DenoisePlanes::build(
        (0, 0, 64, 64),
        [1.0, 1.0],
        &calib,
        |_, _| [0.5; 3],
        Some(&stopped)
    )
    .is_none());

    let planes = planes((0, 0, 64, 64), [1.0, 1.0], &calib, |x, y| {
        [
            0.4 + (x % 5) as f32 * 0.01,
            0.5,
            0.6 + (y % 5) as f32 * 0.01,
        ]
    });
    assert!(DenoiseApply::prepare(&planes, 100.0, 100.0, &calib, Some(&stopped)).is_none());
}

#[test]
fn banded_ai_guide_matches_whole_guide_with_partial_edge_blocks() {
    let size = (67, 69);
    let wb = [1.7, 1.3];
    let calibration = Calibration::default();
    let mean = |x: usize, y: usize| [(x + y) as f32 * 0.001, x as f32 * 0.003, y as f32 * 0.005];
    let expected =
        DenoisePlanes::build((0, 0, size.0, size.1), wb, &calibration, mean, None).unwrap();
    let actual = DenoisePlanes::build_banded(size, wb, &calibration, None, |y, h| {
        let values = (y..y + h)
            .step_by(4)
            .flat_map(|j| (0..size.0).step_by(4).map(move |i| mean(i, j)))
            .collect();
        Ok(Some(values))
    })
    .unwrap()
    .unwrap();
    assert_eq!(actual, expected);
    let cancel = AtomicBool::new(true);
    assert!(
        DenoisePlanes::build_banded(size, wb, &calibration, Some(&cancel), |_, _| panic!(
            "cancelled band requested"
        ))
        .unwrap()
        .is_none()
    );
}
