//! Measure how dark the darkest part of a photo is, for Camera tone (#715).
use super::{roi, DecodedRaw, Frame};
use crate::calibration::MonotoneSpline;
use crate::color::WorkingSpace;
use crate::dcp::{CameraTone, CameraTransform, CreativeLook, NaturalSpline, ToneFit};
use crate::develop::{DevelopSettings, V2Minor};
use rayon::prelude::*;

/// Blocks average out noise, so grain does not read as deep shadow.
const BLOCK: usize = 12;
const ACROSS: usize = 128;
const DOWN: usize = 86;

/// Camera tone and first percentile of scene light at a profile gain of `exposure`.
pub(super) fn camera_tone(
    raw: &DecodedRaw,
    transform: &CameraTransform<'_>,
    look: Option<&CreativeLook>,
    edit: &DevelopSettings,
    exposure: f32,
    blocks: &[[f32; 3]],
) -> (CameraTone, f32) {
    let (dark, bright, spread) = endpoints(
        blocks,
        transform,
        exposure,
        edit.v2_minor == V2Minor::V2_2 && edit.whites > 0.,
    );
    let iso = raw.metadata.iso;
    let points = look.map(|l| l.tone_curve.iter().map(|p| (p[0], p[1])).unzip());
    let points: Option<(Vec<f32>, Vec<f32>)> = points;
    let tone = match edit.v2_minor {
        V2Minor::V2_0 | V2Minor::V2_1 => {
            let finish = points.map(|(xs, ys)| MonotoneSpline::new(&xs, &ys));
            let black = crate::dcp::black(dark, iso).map(|v| v / exposure);
            CameraTone::new(ToneFit::V2_1, black, |v| {
                finish.as_ref().map_or(v, |curve| curve.eval(v))
            })
        }
        V2Minor::V2_2 => {
            let finish = points.map(|(xs, ys)| NaturalSpline::new(&xs, &ys));
            let black =
                crate::dcp::sensor_black(dark, iso, transform, exposure).map(|v| v / exposure);
            CameraTone::new(ToneFit::V2_2, black, |v| {
                finish.as_ref().map_or(v, |curve| curve.eval(v))
            })
            .with_levels(edit.whites, edit.blacks, bright, spread)
        }
    };
    (tone, dark)
}

/// Negative Blacks clips the floor correctly in photos with deep shadows,
/// but a straight levels stretch also pulls the midtones too far down.
/// Fade the correction out for scenes with raised blacks, where a lighter
/// midtone would move away from the reference. Reuse the sensor percentile
/// so the result stays fixed across zoom, crop and exposure changes.
pub(super) fn relief(dark: f32) -> f32 {
    0.085 * ((0.035 - dark) / 0.020).clamp(0., 1.)
}

/// Preserve both clipping points. The initial two percent of black cut
/// already matches gentle mixed edits. Above it, limit the gain's slope
/// to 0.85 so even a negative Whites adjustment cannot reverse the drag.
pub(super) fn preserve_midtones(value: f32, black_point: f32, strength: f32) -> f32 {
    let cut = (black_point - 0.02).max(0.);
    let gain = strength * cut / (cut + 0.10);
    value + gain * value * (1. - value)
}

/// The first percentile of scene luminance and, for positive Whites,
/// the 99th percentile and its distance above the linear mean in stops.
/// All three exclude the user exposure slider.
/// Reads the sensor directly, so every crop and zoom level gets one answer.
fn endpoints(
    blocks: &[[f32; 3]],
    transform: &CameraTransform<'_>,
    exposure: f32,
    measure_white: bool,
) -> (f32, f32, f32) {
    let weights = WorkingSpace::LinearProPhoto.to_xyz_matrix()[1];
    let mut light: Vec<f32> = blocks
        .par_iter()
        .map(|&rgb| {
            let scene = transform.exposed(rgb, exposure);
            weights.iter().zip(scene).map(|(w, v)| w * v).sum::<f32>()
        })
        .filter(|v| v.is_finite())
        .collect();
    if light.is_empty() {
        return (0., 0., 0.);
    }
    let at = light.len() / 100;
    let dark = *light.select_nth_unstable_by(at, f32::total_cmp).1;
    if !measure_white {
        return (dark, 0., 0.);
    }
    let peak = {
        let index = (light.len() - 1) * 99 / 100;
        light
            .select_nth_unstable_by(index, f32::total_cmp)
            .1
            .max(1. / 4096.)
    };
    // Measure the distance from the average to the highlights before
    // flooring the white point. A uniformly dark frame has no spread.
    let mean = light.iter().map(|v| f64::from(v.max(0.))).sum::<f64>() / light.len() as f64;
    let spread = (peak / (mean as f32).max(1. / 4096.)).log2();
    (dark, peak.max(1. / 16.).log2(), spread)
}

/// Share the same sensor grid between Camera tone and global Contrast.
pub(super) fn sample_blocks(raw: &DecodedRaw) -> Vec<[f32; 3]> {
    let (left, top, width, height) = roi(raw);
    let block = BLOCK.min(width).min(height);
    if block == 0 || raw.samples.len() < raw.width * raw.height {
        return Vec::new();
    }
    let frame = Frame::new(raw);
    let (nx, ny) = ((width / block).min(ACROSS), (height / block).min(DOWN));
    let start = |i: usize, n: usize, size: usize| ((2 * i + 1) * size / (2 * n)) - block / 2;
    (0..nx * ny)
        .into_par_iter()
        .map(|i| {
            let x = left + start(i % nx, nx, width).min(width - block);
            let y = top + start(i / nx, ny, height).min(height - block);
            frame.block_mean::<true>(x, y, block, block)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Calibration, DevelopSettings, ProcessVersion, ToneCurve};
    use crate::V2Minor;

    fn edit(blacks: f32, whites: f32) -> DevelopSettings {
        DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: V2Minor::V2_2,
            blacks,
            whites,
            ..Default::default()
        }
    }

    #[test]
    fn only_negative_global_blacks_with_deep_shadows_get_midtone_relief() {
        let calib = Calibration::default();
        let curve = |s: &DevelopSettings, floor| {
            ToneCurve::from_settings(s, &calib, floor, || None).unwrap()
        };
        let mut settings = edit(-100., 0.);
        let mask = ToneCurve::from_sliders([0., 0., 0., 0., -100.], &calib).unwrap();
        let deep = curve(&settings, Some(0.));
        for x in [0., 0.1, 0.2, 1.] {
            assert_eq!(deep.apply(x), mask.apply(x));
        }
        let mid = 0.6;
        let old = mask.apply(mid);
        assert!((0.013..0.016).contains(&(deep.apply(mid) - old)));
        let partial = curve(&settings, Some(0.025)).apply(mid);
        assert!(old < partial && partial < deep.apply(mid));
        assert_eq!(curve(&settings, Some(0.04)).apply(mid), old);
        assert_eq!(curve(&settings, None).apply(mid), old);
        for (version, minor) in [
            (ProcessVersion::V1, V2Minor::V2_2),
            (ProcessVersion::V2, V2Minor::V2_0),
            (ProcessVersion::V2, V2Minor::V2_1),
        ] {
            settings.process_version = version;
            settings.v2_minor = minor;
            assert_eq!(curve(&settings, Some(0.)).apply(mid), old);
        }
        for blacks in [-15., 0., 50., 100.] {
            let mixed = edit(blacks, -50.);
            assert_eq!(
                curve(&mixed, Some(0.)).apply(mid),
                curve(&mixed, Some(0.04)).apply(mid)
            );
        }
    }

    #[test]
    fn negative_blacks_preserve_ramps_and_drag_order_with_whites() {
        let calib = Calibration::default();
        for floor in [0., 0.025, 0.04] {
            for whites in [-100., -50., 0., 50., 100.] {
                let mut previous = [1.; 257];
                for amount in 1..=100 {
                    let settings = edit(-(amount as f32), whites);
                    let curve =
                        ToneCurve::from_settings(&settings, &calib, Some(floor), || None).unwrap();
                    let mut last = 0.;
                    for (i, prior) in previous.iter_mut().enumerate() {
                        let value = curve.apply(i as f32 / 256.);
                        assert!(value >= last && value <= *prior + 1e-6);
                        last = value;
                        *prior = value;
                    }
                }
            }
        }
    }
}
