//! Opt-in manual noise reduction for coarse, block-demosaiced previews (#491).
//! The full-resolution DCT receives frequencies that are already missing at
//! preview resolution. Approximate its remaining reach in sensor pixels with
//! a short pyramid of edge-aware low-pass filters, all on the preview grid.

use super::{
    denoise, is_cancelled, manual::Luminance, smoothstep, DecodedRaw, DevelopSettings, WorkingImage,
};
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::{atomic::AtomicBool, Arc, Mutex};

type Pixel = [f32; 3];

struct Plan {
    // Target variance of each spatial kernel, in preview pixels squared.
    y_var: f32,
    c_var: f32,
    edge_variance: f32,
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
        let tuning = denoise::ChromaTuning::new(s, None);
        let r = (3.0 * (color / 25.0).max(1.0)).round() * tuning.smoothness.exp2();
        let scale = (ds as f32).recip().powi(2);
        Some(Self {
            y_var: 6.0 * scale,
            edge_variance: tuning.variance,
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
    edge_variance: f32,
) -> Pixel {
    let height = source.len() / width;
    let [l, r, b] = source[y * width + x];
    // Use brighter-pixel headroom and a wider range for sparse R/B samples.
    // Fade out each tap from one to two thresholds without per-tap division.
    let y_scale = ((0.015 + 0.05 * l) * noise_scale).powi(2).recip();
    let c_scale = (((0.045 + 0.25 * l) * noise_scale).powi(2) * edge_variance).recip();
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

// The pyramid depends on as-shot gains, the Color radius (including
// Smoothness), and the Color Detail threshold. Luminance controls and
// the Color blend are applied afterwards.
// Retain one target on a fit head, independent of the number of slider edits.
#[derive(Default)]
pub(super) struct Cache(Mutex<Option<Arc<Pyramid>>>);

// Only the original camera pixels define a head. Its memoized derivative
// neither participates in equality nor travels to a mutable scratch clone.
impl Clone for Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

struct Pyramid {
    gains: [f32; 2],
    color_variance: f32,
    edge_variance: f32,
    target: Vec<Pixel>,
    fine: Option<Vec<f32>>,
}

impl Cache {
    fn target(
        &self,
        working: &WorkingImage,
        plan: &Plan,
        gains: [f32; 2],
        store: bool,
        tune: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Arc<Pyramid>> {
        // A full-resolution or AI session never gets here. Bound retention
        // even for unusually large previews, and don't evict the global
        // target for an unrelated mask. Concurrent renders own their Arc.
        // 32 MiB at worst, including the optional fine band.
        let store = store && working.cam.len() <= 2 * 1024 * 1024;
        {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(saved) = slot.as_ref() {
                if gains == saved.gains
                    && (plan.color == 0.
                        || (plan.c_var == saved.color_variance
                            && plan.edge_variance == saved.edge_variance))
                {
                    return Some(Arc::clone(saved));
                }
            }
            if store {
                *slot = None;
            }
        }
        // Don't hold the mutex across the parallel pass or let a cancelled
        // build poison the next edit.
        let target = Arc::new(build(working, plan, gains, store || tune, cancel)?);
        if is_cancelled(cancel) {
            return None;
        }
        if store {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&target));
        }
        Some(target)
    }
}

fn build(
    working: &WorkingImage,
    plan: &Plan,
    gains: [f32; 2],
    keep_fine: bool,
    cancel: Option<&AtomicBool>,
) -> Option<Pyramid> {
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
                    let [dy, dr, db] =
                        low_pass(&source, width, x, y, step, noise_scale, plan.edge_variance);
                    *pixel = [l + y_amount * dy, r + c_amount * dr, b + c_amount * db];
                }
                Some(())
            })?;
        // At 1/4 and smaller the first pass already reaches the target Y
        // variance. Later passes change only chroma, so the blend can
        // derive the fine band directly from the final luminance.
        if step == 1 && working.downsample < 4 && keep_fine {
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

    Some(Pyramid {
        gains,
        color_variance: if plan.color == 0. { 0. } else { plan.c_var },
        edge_variance: plan.edge_variance,
        target: source,
        fine,
    })
}

/// The display and mask paths sample this blend directly. No per-edit
/// camera image allocation or cached image mutation is needed.
pub(super) struct Filter {
    data: Arc<Pyramid>,
    plan: Plan,
    detail: f32,
    contrast: f32,
    fine_weight: f32,
}

impl Filter {
    pub(super) fn prepare(
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        store: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Self>> {
        if is_cancelled(cancel) {
            return None;
        }
        let Some(plan) = Plan::new(settings, working.downsample) else {
            return Some(None);
        };
        let wb = raw.metadata.wb_coeffs;
        let g = if wb[1] > 1e-6 { wb[1] } else { 1.0 };
        let gains = [(wb[0] / g).clamp(0.1, 10.0), (wb[2] / g).clamp(0.1, 10.0)];

        let controls = Luminance::new(settings, None);
        let tune = controls.detail != 0. || controls.contrast != 0.;
        let data = working
            .preview_filter
            .target(working, &plan, gains, store, tune, cancel)?;
        let detail = if controls.detail > 0. {
            0.5 * controls.detail
        } else {
            (1. - plan.luminance) * controls.detail
        };
        Some(Some(Self {
            data,
            plan,
            detail,
            contrast: 0.65 * controls.contrast,
            fine_weight: (2. / working.downsample as f32).powi(2),
        }))
    }

    #[inline]
    pub(super) fn pixel(&self, index: usize, camera: Pixel) -> Pixel {
        let p = self.data.target[index];
        let gains = self.data.gains;
        let [l, r, b] = split(camera, gains);
        let mut dy = (p[0] - l) * self.plan.luminance;
        if self.detail != 0. || self.contrast != 0. {
            let high = match &self.data.fine {
                Some(fine) => fine[index],
                None => (p[0] - l) * self.fine_weight,
            };
            let low = p[0] - l - high;
            dy -= self.plan.luminance * (self.detail * high + self.contrast * low);
        }
        let dr = (p[1] - r) * self.plan.color;
        let db = (p[2] - b) * self.plan.color;
        [
            (camera[0] + (dy + dr) / gains[0]).max(0.0),
            (camera[1] + dy - 0.5 * (dr + db)).max(0.0),
            (camera[2] + (dy + db) / gains[1]).max(0.0),
        ]
    }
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
    let Some(filter) = Filter::prepare(working, raw, settings, false, cancel)? else {
        return Some(Cow::Borrowed(working));
    };
    let mut cam = vec![[0.; 3]; working.cam.len()];
    cam.par_chunks_mut(working.width)
        .enumerate()
        .try_for_each(|(y, row)| {
            if is_cancelled(cancel) {
                return None;
            }
            for (x, pixel) in row.iter_mut().enumerate() {
                let i = y * working.width + x;
                *pixel = filter.pixel(i, working.cam[i]);
            }
            Some(())
        })?;
    Some(Cow::Owned(WorkingImage {
        cam,
        preview_filter: Cache::default(),
        denoise: None,
        ai_plate: None,
        highlight_cache: working.highlight_cache.clone(),
        ..*working
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{tests::synth_raw, CpuRenderer, ProcessVersion, RenderParams};
    use super::*;

    #[test]
    fn cache_is_private_to_the_head_and_only_reuses_matching_color_guides() {
        let raw = synth_raw(64, 48, 4095, [2., 1., 1.5, 1.], None, |x, y| {
            ((x + 13 * y) % 300 + 400) as u16
        });
        let head = CpuRenderer::default()
            .working_image(
                &raw,
                &RenderParams {
                    downsample: 2,
                    region: None,
                },
                None,
            )
            .unwrap();
        let before = head.clone();
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V2,
            color_nr: 25.,
            luma_nr: 0.,
            ..Default::default()
        };
        let filtered = |s: &DevelopSettings, local: bool| {
            Filter::prepare(&head, &raw, s, !local, None)
                .unwrap()
                .unwrap()
        };
        let initial = filtered(&settings, false);
        settings.luma_nr = 80.;
        settings.luma_contrast = 35.;
        settings.luma_detail = 75.;
        settings.color_nr = 12.;
        let blend = filtered(&settings, false);
        assert!(Arc::ptr_eq(&initial.data, &blend.data));
        assert!(Arc::ptr_eq(&initial.data, &filtered(&settings, true).data));
        settings.color_nr = 100.;
        assert!(!Arc::ptr_eq(&initial.data, &filtered(&settings, true).data));
        let cancelled = AtomicBool::new(true);
        assert!(Filter::prepare(&head, &raw, &settings, true, Some(&cancelled)).is_none());
        settings.color_nr = 25.;
        assert!(Arc::ptr_eq(&initial.data, &filtered(&settings, false).data));
        let mut other = raw.clone();
        other.metadata.wb_coeffs[0] = 1.4;
        let different = Filter::prepare(&head, &other, &settings, true, None)
            .unwrap()
            .unwrap();
        assert!(!Arc::ptr_eq(&initial.data, &different.data));
        settings.color_nr = 100.;
        assert!(!Arc::ptr_eq(
            &initial.data,
            &filtered(&settings, false).data
        ));
        assert_eq!(before, head);
        assert!(head.clone().preview_filter.0.lock().unwrap().is_none());
    }
}
