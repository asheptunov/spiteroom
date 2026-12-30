//! Global Contrast with Camera tone in V2.2. A photo with most of its light near the bright
//! end needs a higher pivot. Measure that position before exposure and WB,
//! so changing either slider or zooming never moves the pivot.
use super::{brightness, exp2, log2, luminance_weights, quantile, DecodedRaw};
use crate::render::highlight_recovery;

pub(in crate::render) fn position(
    raw: &DecodedRaw,
    gains: Option<[f32; 3]>,
    blocks: &[[f32; 3]],
) -> f32 {
    let weights = luminance_weights(raw, highlight_recovery::as_shot_wb(raw, gains));
    let mut stops: Vec<_> = blocks
        .iter()
        .map(|&rgb| brightness(rgb, weights))
        .filter(|s| s.is_finite())
        .collect();
    stops.sort_unstable_by(f32::total_cmp);
    position_sorted(&stops)
}

fn position_sorted(stops: &[f32]) -> f32 {
    if stops.is_empty() {
        return 0.5;
    }
    let low = quantile(stops, 0.002);
    let range = quantile(stops, 0.998) - low;
    // Fade to a neutral pivot when the scene has little tonal range.
    let sum = stops.iter().map(|&s| f64::from(exp2(0.5 * s))).sum::<f64>();
    let base = 2. * log2((sum / stops.len() as f64) as f32);
    (0.5 + (base - low - 0.5 * range) / range.max(0.5)).clamp(0., 1.)
}

// Coefficients fitted at half and full travel on each side of zero.
// Work in log odds to keep the endpoints fixed without clipping.
pub(in crate::render) fn apply(v: f32, amount: f32, position: f32) -> f32 {
    if v <= 0. || v >= 1. || amount == 0. {
        return v;
    }
    let [half, full] = if amount < 0. {
        [
            [-0.186, -0.058, 0.409, -0.093],
            [-0.339, -0.109, 0.740, -0.169],
        ]
    } else {
        [
            [0.369, 0.082, -0.585, -0.415],
            [1.268, 0.193, -1.376, -2.871],
        ]
    };
    let odds = log2(v / (1. - v)) * std::f32::consts::LN_2;
    let curve = |[b, s, k, r]: [f32; 4]| {
        let z = (1. + b) * odds + s + k * (position - 0.5) + r * (v - 0.5);
        1. / (1. + exp2(-z * std::f32::consts::LOG2_E))
    };
    let t = 2. * amount.abs().min(1.);
    // The two fits can cross near the pivot. Never reverse a slider drag.
    let end = curve(full);
    let middle = curve(half).clamp(v.min(end), v.max(end));
    if t <= 1. {
        v + t * (middle - v)
    } else {
        middle + (t - 1.) * (end - middle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flat_scenes_have_a_centered_pivot() {
        assert_eq!(position_sorted(&[]), 0.5);
        assert!((position_sorted(&[-5.; 100]) - 0.5).abs() < 0.001);
    }
    #[test]
    fn only_global_v2_2_contrast_samples_the_scene() {
        use crate::render::{CpuRenderer, ToneCurve};
        use crate::{DevelopSettings, ProcessVersion, V2Minor};
        let cpu = CpuRenderer::default();
        let calib = &cpu.calibration;
        let legacy = ToneCurve::from_sliders([50., 0., 0., 0., 0.], calib).unwrap();
        for (process_version, v2_minor) in [
            (ProcessVersion::V1, V2Minor::V2_2),
            (ProcessVersion::V2, V2Minor::V2_0),
            (ProcessVersion::V2, V2Minor::V2_1),
        ] {
            let edit = DevelopSettings {
                process_version,
                v2_minor,
                contrast: 50.,
                ..Default::default()
            };
            let curve =
                ToneCurve::from_settings(&edit, calib, None, || panic!("unexpected scene scan"))
                    .unwrap();
            assert_eq!(curve.apply(0.4), legacy.apply(0.4));
        }
        let mut edit = DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: V2Minor::V2_2,
            whites: 10.,
            ..Default::default()
        };
        assert!(
            ToneCurve::from_settings(&edit, calib, None, || panic!("inactive contrast"))
                .unwrap()
                .contrast_position
                .is_none()
        );
        edit.contrast = 50.;
        let render = |p| {
            ToneCurve::from_settings(&edit, calib, Some(0.), || Some(p))
                .unwrap()
                .apply(0.4)
        };
        assert!(render(0.25) > render(0.75));
    }
    #[test]
    fn no_reversal_on_either_side_of_zero() {
        for p in [0., 0.25, 0.5, 0.75, 1.] {
            for sign in [-1., 1.] {
                for i in 1..256 {
                    let v = i as f32 / 256.;
                    let middle = apply(v, 0.5 * sign, p);
                    let end = apply(v, sign, p);
                    assert!((middle - v) * (end - middle) >= -1e-7);
                }
            }
        }
    }

    #[test]
    fn contrast_preserves_order_and_endpoints() {
        for p in [0., 0.25, 0.5, 0.75, 1.] {
            for step in -10..=10 {
                let amount = step as f32 / 10.;
                assert_eq!(apply(0., amount, p), 0.);
                assert_eq!(apply(1., amount, p), 1.);
                let mut last = 0.;
                for i in 1..=1024 {
                    let v = i as f32 / 1024.;
                    let result = apply(v, amount, p);
                    if step == 0 {
                        assert_eq!(result, v);
                    }
                    assert!(result >= last);
                    last = result;
                }
            }
        }
    }
}
