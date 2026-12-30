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

/// Camera tone for this photo, at a profile gain of `exposure`.
pub(super) fn camera_tone(
    raw: &DecodedRaw,
    transform: &CameraTransform<'_>,
    look: Option<&CreativeLook>,
    edit: &DevelopSettings,
    exposure: f32,
    blocks: &[[f32; 3]],
) -> CameraTone {
    let (dark, bright, spread) = endpoints(
        blocks,
        transform,
        exposure,
        edit.v2_minor == V2Minor::V2_2 && edit.whites > 0.,
    );
    let iso = raw.metadata.iso;
    let points = look.map(|l| l.tone_curve.iter().map(|p| (p[0], p[1])).unzip());
    let points: Option<(Vec<f32>, Vec<f32>)> = points;
    match edit.v2_minor {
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
    }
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
