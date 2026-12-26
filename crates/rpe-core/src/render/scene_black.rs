//! Measure how dark the darkest part of a photo is, for Camera tone (#715).
use super::{roi, DecodedRaw, Frame};
use crate::{color::WorkingSpace, dcp::CameraTransform};
use rayon::prelude::*;

/// Blocks average out noise, so grain does not read as deep shadow.
const BLOCK: usize = 12;
const ACROSS: usize = 128;
const DOWN: usize = 86;

/// Scene luminance at the darkest 1% of the whole photo at gain `exposure`.
/// Reads the sensor directly, so every crop and zoom level gets one answer.
pub(super) fn darkest(raw: &DecodedRaw, transform: &CameraTransform<'_>, exposure: f32) -> f32 {
    let (left, top, width, height) = roi(raw);
    let block = BLOCK.min(width).min(height);
    if block == 0 || raw.samples.len() < raw.width * raw.height {
        return 0.;
    }
    let frame = Frame::new(raw);
    let (nx, ny) = ((width / block).min(ACROSS), (height / block).min(DOWN));
    let start = |i: usize, n: usize, size: usize| ((2 * i + 1) * size / (2 * n)) - block / 2;
    let weights = WorkingSpace::LinearProPhoto.to_xyz_matrix()[1];
    let mut light: Vec<f32> = (0..nx * ny)
        .into_par_iter()
        .map(|i| {
            let x = left + start(i % nx, nx, width).min(width - block);
            let y = top + start(i / nx, ny, height).min(height - block);
            let scene = transform.exposed(frame.block_mean::<true>(x, y, block, block), exposure);
            weights.iter().zip(scene).map(|(w, v)| w * v).sum::<f32>()
        })
        .filter(|v| v.is_finite())
        .collect();
    if light.is_empty() {
        return 0.;
    }
    let at = light.len() / 100;
    *light.select_nth_unstable_by(at, f32::total_cmp).1
}
