//! Opt-in manual noise reduction for coarse, block-demosaiced previews (#491).
//! The full-resolution DCT receives frequencies that are already missing at
//! preview resolution. Approximate its remaining reach in sensor pixels with
//! a short pyramid of edge-aware low-pass filters, all on the preview grid.

use super::{
    denoise, is_cancelled, manual::Luminance, smoothstep, DecodedRaw, DevelopSettings, WorkingImage,
};
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

type Pixel = [f32; 3];

struct Plan {
    // Target variance of each spatial kernel, in preview pixels squared.
    y_var: f32,
    c_var: f32,
    luminance: f32,
    color: f32,
}

impl Plan {
    fn new(s: &DevelopSettings, ds: usize) -> Option<Self> {
        let luma = denoise::effective_luma_amount(s.luma_nr) * 0.01;
        let color = denoise::effective_color_amount(s.color_nr);
        if ds <= 1 || s.ai_denoise.enabled || (luma == 0.0 && color == 0.0) {
            return None;
        }
        // The 1:1 luma filter works within eight-pixel blocks. In the
        // flat limit Color approximates two radius-r box filters on the
        // quarter-size grid. Scale their variances into preview units.
        let r = (3.0 * (color / 25.0).max(1.0)).round();
        let scale = (ds as f32).recip().powi(2);
        Some(Self {
            y_var: 6.0 * scale,
            c_var: (2.0 * 16.0 / 3.0) * r * (r + 1.0) * scale,
            luminance: luma + 0.35 * (1.0 - luma) * smoothstep(0.0, 0.25, luma),
            color: (color / 25.0).min(1.0),
        })
    }

    // A separable [1 2 1]/4 pass with tap spacing d adds d²/2 variance per
    // axis. Interpolate the final level to avoid jumps across zoom levels.
    fn levels(&self) -> impl Iterator<Item = (usize, f32, f32)> + '_ {
        let mut done = 0.0;
        let mut step = 1;
        std::iter::from_fn(move || {
            let variance = 0.5 * (step * step) as f32;
            let fraction = |target: f32| ((target - done) / variance).clamp(0.0, 1.0);
            let y = fraction(self.y_var);
            let c = fraction(self.c_var);
            if (self.luminance == 0.0 || y == 0.0) && (self.color == 0.0 || c == 0.0) {
                return None;
            }
            let level = (step, y, c);
            done += variance;
            step *= 2;
            Some(level)
        })
    }
}

/// Extra padding in output pixels before subsequent sharpening and geometry.
/// Pass the same settings and scale to [prepare].
pub fn support(settings: &DevelopSettings, downsample: usize) -> usize {
    Plan::new(settings, downsample)
        .map(|plan| plan.levels().map(|(step, _, _)| step).sum())
        .unwrap_or(0)
}

fn split([r, g, b]: Pixel, [wr, wb]: [f32; 2]) -> Pixel {
    let y = (r * wr + 2.0 * g + b * wb) * 0.25;
    [y, r * wr - y, b * wb - y]
}

// Aggregate differences from the center. Rejected neighbors leave their
// weight on the center. Use the same edge weight for both chroma components,
// including cases where two colors have equal brightness.
fn low_pass(
    source: &[Pixel],
    width: usize,
    x: usize,
    y: usize,
    step: usize,
    noise_scale: f32,
) -> Pixel {
    let height = source.len() / width;
    let [l, r, b] = source[y * width + x];
    // Use brighter-pixel headroom and a wider range for sparse R/B samples.
    // Fade out each tap from one to two thresholds without per-tap division.
    let y_scale = ((0.015 + 0.05 * l) * noise_scale).powi(2).recip();
    let c_scale = ((0.045 + 0.25 * l) * noise_scale).powi(2).recip();
    let mut sum = [0.0; 3];
    let columns = [x.saturating_sub(step), x, (x + step).min(width - 1)];
    let rows = [y.saturating_sub(step), y, (y + step).min(height - 1)];
    for (j, row) in rows.into_iter().enumerate() {
        for (i, col) in columns.into_iter().enumerate() {
            if (i, j) == (1, 1) {
                continue;
            }
            let [yy, rr, bb] = source[row * width + col];
            let (dy, dr, db) = (yy - l, rr - r, bb - b);
            let spatial = if i == 1 || j == 1 { 0.125 } else { 0.0625 };
            let wy = spatial * (1.0 - smoothstep(1.0, 4.0, y_scale * dy * dy));
            let wc = wy * (1.0 - smoothstep(1.0, 4.0, c_scale * (dr * dr + db * db)));
            sum[0] += wy * dy;
            sum[1] += wc * dr;
            sum[2] += wc * db;
        }
    }
    sum
}

/// Prepare a private filtered preview for the render tail. The edit-invariant
/// head remains reusable. A full-resolution head, AI session or disabled pair
/// of sliders passes through unchanged. Cancellation discards the partial pass.
pub fn prepare<'a>(
    working: &'a WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: Option<&AtomicBool>,
) -> Option<Cow<'a, WorkingImage>> {
    if is_cancelled(cancel) {
        return None;
    }
    let Some(plan) = Plan::new(settings, working.downsample) else {
        return Some(Cow::Borrowed(working));
    };
    let wb = raw.metadata.wb_coeffs;
    let g = if wb[1] > 1e-6 { wb[1] } else { 1.0 };
    let gains = [(wb[0] / g).clamp(0.1, 10.0), (wb[2] / g).clamp(0.1, 10.0)];
    let width = working.width;
    let mut source = vec![[0.0; 3]; working.cam.len()];
    source
        .par_chunks_mut(width)
        .zip(working.cam.par_chunks(width))
        .try_for_each(|(row, original)| {
            if is_cancelled(cancel) {
                return None;
            }
            for (p, &camera) in row.iter_mut().zip(original) {
                *p = split(camera, gains);
            }
            Some(())
        })?;
    let mut scratch = vec![[0.0; 3]; source.len()];
    // Decimation averages away noise. Use the square root of the linear
    // reduction since neighboring demosaiced samples remain correlated.
    let noise_scale = (2.0 / working.downsample as f32).sqrt();
    let controls = Luminance::new(settings, None);
    let mut fine = None;
    for (step, y_amount, c_amount) in plan.levels() {
        scratch
            .par_chunks_mut(width)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (x, pixel) in row.iter_mut().enumerate() {
                    let [l, r, b] = source[y * width + x];
                    let [dy, dr, db] = low_pass(&source, width, x, y, step, noise_scale);
                    *pixel = [l + y_amount * dy, r + c_amount * dr, b + c_amount * db];
                }
                Some(())
            })?;
        // Preserve the first pyramid band only for non-default controls.
        // Blend at the end so neither control changes Color's edge guide.
        if step == 1 && y_amount > 0. && (controls.detail != 0. || controls.contrast != 0.) {
            let fine_weight = (2. / working.downsample as f32).powi(2);
            fine = Some(
                scratch
                    .par_iter()
                    .zip(&source)
                    .map(|(after, before)| (after[0] - before[0]) * fine_weight)
                    .collect::<Vec<_>>(),
            );
        }
        std::mem::swap(&mut source, &mut scratch);
    }
    drop(scratch);
    source
        .par_chunks_mut(width)
        .zip(working.cam.par_chunks(width))
        .enumerate()
        .try_for_each(|(y, (row, original))| {
            if is_cancelled(cancel) {
                return None;
            }
            for (x, (p, &camera)) in row.iter_mut().zip(original).enumerate() {
                let [l, r, b] = split(camera, gains);
                let mut dy = (p[0] - l) * plan.luminance;
                if let Some(fine) = &fine {
                    let high = fine[y * width + x];
                    let low = p[0] - l - high;
                    let detail = if controls.detail > 0. {
                        0.5 * controls.detail
                    } else {
                        (1. - plan.luminance) * controls.detail
                    };
                    dy -= plan.luminance * (detail * high + 0.65 * controls.contrast * low);
                }
                let dr = (p[1] - r) * plan.color;
                let db = (p[2] - b) * plan.color;
                *p = [
                    (camera[0] + (dy + dr) / gains[0]).max(0.0),
                    (camera[1] + dy - 0.5 * (dr + db)).max(0.0),
                    (camera[2] + (dy + db) / gains[1]).max(0.0),
                ];
            }
            Some(())
        })?;
    Some(Cow::Owned(WorkingImage {
        cam: source,
        denoise: None,
        ai_plate: None,
        highlight_cache: working.highlight_cache.clone(),
        ..*working
    }))
}
