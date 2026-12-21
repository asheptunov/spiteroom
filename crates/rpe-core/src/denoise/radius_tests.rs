use super::*;
use crate::denoise::{Calibration, ChromaTuning, DenoiseApply, DenoisePlanes};
use crate::DevelopSettings;
use std::sync::Arc;

#[test]
fn fractional_windows_match_direct_weights_at_truncated_edges() {
    for (w, h) in [(1, 1), (2, 9), (13, 3), (17, 19)] {
        let src: Vec<_> = (0..w * h)
            .map(|i| ((i * 57 + 1) % 119) as f32 / 84. - 0.5)
            .collect();
        for r in [1., 1.01f32, 2.5, 3.9, 6., 17.25] {
            let values = fractional_box(&src, w, h, r, None).unwrap();
            if r.fract() == 0. {
                assert_eq!(values, box_blur(&src, w, h, r as usize, None).unwrap());
            }
            for (i, v) in values.iter().enumerate() {
                let tap = |a: usize, b: usize| (1. + r - a.abs_diff(b) as f32).clamp(0., 1.);
                let mut sum = 0.;
                let mut total = 0.;
                for (j, sample) in src.iter().enumerate() {
                    let weight = tap(i % w, j % w) * tap(i / w, j / w);
                    sum += weight * sample;
                    total += weight;
                }
                assert!((v - sum / total).abs() < 2e-6, "{i} at {w}x{h}, r={r}");
            }
        }
        let cancel = AtomicBool::new(true);
        assert!(fractional_box(&src, w, h, 2.125, Some(&cancel)).is_none());
    }
}

#[test]
fn custom_calibration_reaches_start_at_the_actual_default_and_never_retreat() {
    let f = ColorFilter {
        limit_spread: true,
        smooth: true,
    };
    for base in [0.5, 1., 1.5, 2.25, 2.75, 3., 3.2, 4., 6.] {
        let mut last = f.reach(base, 1.);
        assert_eq!(last, base.round().max(1.));
        assert_eq!(f.spread_gain(base, last), 0.);
        for n in 1..=3000 {
            let r = f.reach(base, 1. + n as f32 / 1000.);
            assert!((last..=last + 0.02).contains(&r), "{base} {last}→{r}");
            last = r;
        }
    }
}

#[test]
fn retained_pair_depends_on_fractional_reach_and_effective_gain() {
    let c = Calibration::default();
    let p = DenoisePlanes::build(
        (0, 0, 100, 96),
        [1., 1.],
        &c,
        |x, y| [x as f32 / 100., 0.1, y as f32 / 120.],
        None,
    )
    .unwrap();
    let target = |radius, gain, retain| {
        p.stronger_target(radius, 0.001, retain, gain, None)
            .unwrap()
    };
    let pair = target(4.3, 0.25, true);
    assert!(Arc::ptr_eq(&pair, &target(4.3, 0.25, false)));
    assert!(!Arc::ptr_eq(&pair, &target(4.31, 0.25, false)));
    assert!(!Arc::ptr_eq(&pair, &target(4.3, 0.26, false)));
    assert!(Arc::ptr_eq(&pair, &target(4.3, 0.25, true)));
    let cancel = AtomicBool::new(true);
    assert!(p
        .stronger_target(4.3, 0.001, true, 0.25, Some(&cancel))
        .is_none());
    assert!(Arc::ptr_eq(&pair, &target(4.3, 0.25, true)));
}

// Alternating tints with staggered brightness edges. Include a guide with
// genuinely negative channel values and use direct camera floats so that
// output quantization cannot conceal a jump at the half-radius boundaries.
#[test]
fn positive_and_signed_camera_fields_cross_radius_and_guard_boundaries_smoothly() {
    let c = Calibration::default();
    let (w, h) = (140, 64);
    for signed in [false, true] {
        let field = |x: usize, y: usize| {
            let i = x / 4;
            let j = y / 4;
            let phase = (i + 2 * j) % 33;
            let n = ((i * 17 + j * 19) % 43) as f32 / 43. - 0.5;
            let l = if phase == 23 { 0.025 } else { 0.14 + 0.029 * n };
            let tint = if phase <= 4 {
                -0.28
            } else if phase < 19 {
                0.2
            } else {
                -0.1
            };
            let v = if signed {
                tint + 0.08 * n
            } else {
                l * (tint * 2.7 + 0.16 * n)
            };
            [l + v, l, l - v]
        };
        let p = DenoisePlanes::build((0, 0, w, h), [1., 1.], &c, field, None).unwrap();
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        for s in [0., 50., 100.] {
            edit.color_smoothness = s;
            let draw = |color: f32, smooth: bool| {
                let mut t = ChromaTuning::new(&edit, None);
                t.filter.smooth = smooth;
                let mut pass =
                    DenoiseApply::prepare_scoped(&p, color, 0., &c, true, t.filter, None)
                        .unwrap()
                        .tune_color(Some(800), t, &c, None)
                        .unwrap();
                pass.align_xtrans(false, Some((w, h)));
                pass.blend_signed_color(1.);
                let mut out = vec![];
                for y in (0..h).step_by(3) {
                    for x in (0..w).step_by(3) {
                        out.extend(pass.apply(x, y, field(x, y)));
                    }
                }
                out
            };
            assert_eq!(draw(25., false), draw(25., true));
            let peak = |color: f32, smooth: bool| {
                let a = draw((color - 0.001).max(25.), smooth);
                let b = draw(color + 0.001, smooth);
                a.iter()
                    .zip(b)
                    .map(|(v, u)| (v - u).abs())
                    .fold(0f32, f32::max)
            };
            if s == 50. {
                assert!(peak(37.5, false) > 0.005);
            }
            for amount in [
                25., 27.083334, 29.166666, 33., 33.333332, 37.5, 41.666668, 45.833332, 62.5,
                79.166664,
            ] {
                let d = peak(amount, true);
                assert!(
                    d < 0.002,
                    "signed={signed} smoothness={s} at {amount} changed {d}"
                );
            }
        }
    }
}
