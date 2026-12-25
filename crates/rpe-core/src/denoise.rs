//! Manual Color and Luminance noise reduction for global and local edits.
//! Retains full-roi quarter-res raw `Y/Cr/Cb` plus legacy Color-25 targets in
//! as-shot-neutralized linear camera RGB; no full-res duplicate camera buffer.
use crate::calibration::Calibration;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

mod cells;
mod chroma;
mod chroma_pyramid;
mod guided;
pub(crate) mod moire;
pub(crate) mod noise_model;
mod radius;
mod spread;
mod stronger;
mod xtrans;
pub(crate) use chroma::{chroma_sensitivity, chroma_variance, Tuning as ChromaTuning};
pub(crate) use chroma_pyramid::defringe::project_nonneg;
pub(crate) use guided::guided_filter;
use guided::guided_pair;
pub(crate) use noise_model::NoiseModel;
use radius::ColorFilter;
pub(crate) use radius::{effective_color_amount, effective_luma_amount};

/// Full-res pixels per quarter-res plane sample (per axis).
const SCALE: usize = 4;

#[inline]
fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// Edit-invariant full-roi denoise data retained by a full-resolution head.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DenoisePlanes {
    /// Mosaic coords of the roi origin (plane sample (0,0) covers this).
    x0: usize,
    y0: usize,
    /// Quarter-res plane dimensions.
    qw: usize,
    qh: usize,
    /// Raw `Y/Cr/Cb` plus the default guided-filtered Cr/Cb targets in the
    /// as-shot-neutralized space described below.
    y: Vec<f32>,
    raw_cr: Vec<f32>,
    raw_cb: Vec<f32>,
    default_cr: Vec<f32>,
    default_cb: Vec<f32>,
    nyquist: Vec<f32>,
    noise: NoiseModel,
    stronger: stronger::Cache,
    /// As-shot WB gains `[r, b]` (relative to green), aligning grays with the Y
    /// axis pre-WB so the pass stays edit-invariant and cacheable (#83).
    wb: [f32; 2],
}

impl DenoisePlanes {
    #[cfg(test)]
    pub(crate) fn guide_allocation(&self) -> *const f32 {
        self.y.as_ptr()
    }

    pub(crate) fn neutral_gains(&self) -> [f32; 2] {
        self.wb
    }

    pub(crate) fn set_nyquist(&mut self, nyquist: Vec<f32>) {
        self.nyquist = nyquist;
    }

    pub(crate) fn noise_model(&self) -> NoiseModel {
        self.noise
    }

    pub(crate) fn set_noise_model(&mut self, noise: NoiseModel) {
        self.noise = noise;
    }

    /// Build raw planes and exact legacy Color-25 targets for `roi`. `None` on cancel.
    pub(crate) fn build(
        roi: (usize, usize, usize, usize),
        wb: [f32; 2],
        calib: &Calibration,
        sample: impl Fn(usize, usize) -> [f32; 3] + Sync,
        cancel: Option<&AtomicBool>,
    ) -> Option<DenoisePlanes> {
        if is_cancelled(cancel) {
            return None;
        }
        let (x0, y0, rw, rh) = roi;
        let (qw, qh) = (rw.div_ceil(SCALE).max(1), rh.div_ceil(SCALE).max(1));

        let mut y = vec![0.0f32; qw * qh];
        let mut raw_cr = vec![0.0f32; qw * qh];
        let mut raw_cb = vec![0.0f32; qw * qh];
        y.par_chunks_mut(qw)
            .zip(raw_cr.par_chunks_mut(qw))
            .zip(raw_cb.par_chunks_mut(qw))
            .enumerate()
            .for_each(|(j, ((yr, crr), cbr))| {
                if is_cancelled(cancel) {
                    return;
                }
                for i in 0..qw {
                    let [r, g, b] = sample(x0 + i * SCALE, y0 + j * SCALE);
                    let (r, b) = (r * wb[0], b * wb[1]);
                    let y = (r + 2.0 * g + b) / 4.0;
                    yr[i] = y;
                    crr[i] = r - y;
                    cbr[i] = b - y;
                }
            });
        if is_cancelled(cancel) {
            return None;
        }

        let radius = (calib.chroma_nr_radius.round() as usize).max(1);
        let eps = calib.chroma_nr_epsilon.max(1e-8);
        let [default_cr, default_cb] =
            guided_pair(&y, [&raw_cr, &raw_cb], qw, qh, radius, eps, cancel)?;
        if is_cancelled(cancel) {
            return None;
        }
        Some(DenoisePlanes {
            x0,
            y0,
            qw,
            qh,
            y,
            raw_cr,
            raw_cb,
            default_cr,
            default_cb,
            nyquist: Vec::new(),
            noise: NoiseModel::default(),
            stronger: stronger::Cache::default(),
            wb,
        })
    }

    #[inline]
    fn sample_planes<const N: usize>(&self, planes: [&[f32]; N], x: usize, y: usize) -> [f32; N] {
        // Plane sample (i, j) averages [4i..4i+4] × [4j..4j+4], centered at +1.5.
        let (i0, i1, fu) = xtrans::guide_axis(x - self.x0, self.qw);
        let (j0, j1, fv) = xtrans::guide_axis(y - self.y0, self.qh);
        planes.map(|plane| {
            let top = plane[j0 * self.qw + i0] * (1.0 - fu) + plane[j0 * self.qw + i1] * fu;
            let bot = plane[j1 * self.qw + i0] * (1.0 - fu) + plane[j1 * self.qw + i1] * fu;
            top * (1.0 - fv) + bot * fv
        })
    }
}

/// Once-per-tail-render targets and amounts borrowed from a settings-free
/// [`DenoisePlanes`] head.
pub(crate) struct DenoiseApply<'a> {
    planes: &'a DenoisePlanes,
    edge_guard: Option<chroma::EdgeGuard>,
    negative_weight: f32,
    color_amount: f32,
    color_strength: f32,
    stronger: Option<stronger::Pair>,
    retain_stronger: bool,
    target_rows: usize,
    luma_amount: f32,
    luma_target: Option<Vec<f32>>,
}

impl<'a> DenoiseApply<'a> {
    pub(crate) fn prepare(
        planes: &'a DenoisePlanes,
        color_nr: f32,
        luma_nr: f32,
        calib: &Calibration,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let filter = ColorFilter::default();
        let scope = planes.full(true);
        Self::prepare_scoped(planes, color_nr, luma_nr, calib, scope, filter, cancel)
    }

    pub(crate) fn prepare_scoped(
        planes: &'a DenoisePlanes,
        color_nr: f32,
        luma_nr: f32,
        calib: &Calibration,
        scope: stronger::Scope,
        filter: ColorFilter,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        if is_cancelled(cancel) {
            return None;
        }
        let color_amount = effective_color_amount(color_nr);
        let luma_amount = effective_luma_amount(luma_nr);
        let base = calib.chroma_nr_strength.clamp(0.0, 1.0);

        let stronger =
            if !(filter.smooth && filter.chroma_pyramid) && color_amount > 25.0 && base > 0.0 {
                let scale = color_amount / 25.0;
                let radius = filter.reach(calib.chroma_nr_radius, scale);
                let gain = filter.spread_gain(calib.chroma_nr_radius, radius);
                let eps = (calib.chroma_nr_epsilon * scale).max(1e-8);
                Some(planes.stronger_target(radius, eps, scope, gain, cancel)?)
            } else {
                None
            };
        if is_cancelled(cancel) {
            return None;
        }

        let luma_target = if luma_amount > 0.0 {
            let radius = (calib.chroma_nr_radius.round() as usize).max(1);
            let eps = calib.chroma_nr_epsilon.max(1e-8);
            Some(guided_filter(
                &planes.y, &planes.y, planes.qw, planes.qh, radius, eps, cancel,
            )?)
        } else {
            None
        };
        if is_cancelled(cancel) {
            return None;
        }

        Some(DenoiseApply {
            planes,
            edge_guard: None,
            negative_weight: 0.,
            color_amount,
            color_strength: if color_amount <= 25.0 {
                base * (color_amount / 25.0)
            } else {
                base
            },
            stronger,
            retain_stronger: scope.retain,
            target_rows: scope.rows,
            luma_amount,
            luma_target,
        })
    }

    /// Blend signed samples toward the denoised endpoint while Luma NR is active.
    pub(crate) fn blend_signed_color(&mut self, blend: f32) {
        self.negative_weight = 1. - self.color_strength * (1. - blend);
    }

    #[inline]
    pub(crate) fn apply_relative(&self, x: usize, y: usize, cam: [f32; 3]) -> [f32; 3] {
        self.apply(self.planes.x0 + x, self.planes.y0 + y, cam)
    }

    #[inline]
    pub(crate) fn apply(&self, x: usize, y: usize, cam: [f32; 3]) -> [f32; 3] {
        let p = self.planes;
        let mut cam = cam;
        if self.color_amount > 0.0 && self.color_strength > 0.0 {
            let [cr_plane, cb_plane] = self.color_planes();
            let y_bar = self.y_bar_plane();
            let bilinear = match y_bar {
                Some(yb) => p.sample_planes([cr_plane, cb_plane, yb], x, y),
                None => {
                    let [cr, cb] = p.sample_planes([cr_plane, cb_plane], x, y);
                    [cr, cb, 0.0]
                }
            };
            let (rn, bn) = (cam[0] * p.wb[0], cam[2] * p.wb[1]);
            let y_pix = (rn + 2.0 * cam[1] + bn) / 4.0;
            let [cr, cb] = match &self.edge_guard {
                Some(g) => chroma_pyramid::apply_guard(
                    p,
                    g,
                    (x, y),
                    [y_pix, rn - y_pix, bn - y_pix],
                    [cr_plane, cb_plane],
                    y_bar,
                    bilinear,
                ),
                None => [bilinear[0], bilinear[1]],
            };
            let smoothed = [
                (y_pix + cr) / p.wb[0],
                y_pix - (cr + cb) / 2.0,
                (y_pix + cb) / p.wb[1],
            ];
            let s = self.color_strength;
            cam = std::array::from_fn(|i| cam[i] + (smoothed[i] - cam[i]) * s);
            if self.negative_weight < 1. {
                if self.preserves_hue_on_clamp() {
                    let clamped = project_nonneg(cam, p.wb);
                    let w = self.negative_weight;
                    cam = std::array::from_fn(|i| clamped[i] + (cam[i] - clamped[i]) * w);
                } else if self.negative_weight == 0. {
                    cam = cam.map(|v| v.max(0.));
                } else {
                    cam = cam.map(|v| if v < 0. { v * self.negative_weight } else { v });
                }
            }
        }

        if let Some(target) = &self.luma_target {
            let [target_y] = p.sample_planes([target], x, y);
            let (rn, bn) = (cam[0] * p.wb[0], cam[2] * p.wb[1]);
            let y_pix = (rn + 2.0 * cam[1] + bn) / 4.0;
            let delta = (target_y - y_pix) * (self.luma_amount / 100.0);
            cam = [
                ((rn + delta) / p.wb[0]).max(0.0),
                (cam[1] + delta).max(0.0),
                ((bn + delta) / p.wb[1]).max(0.0),
            ];
        }
        cam
    }
}

/// Separable box mean with radius `r` (window `2r+1`, clamped at borders and
/// normalized by the actual window size). O(n) via running sums.
pub(crate) fn box_blur(
    src: &[f32],
    w: usize,
    h: usize,
    r: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    if is_cancelled(cancel) {
        return None;
    }
    // Horizontal pass, rows in parallel.
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return;
        }
        let src_row = &src[y * w..][..w];
        let mut acc = 0.0f32;
        let mut cnt = r.min(w);
        for v in &src_row[..cnt] {
            acc += v;
        }
        for x in 0..w {
            if x + r < w {
                acc += src_row[x + r];
                cnt += 1;
            }
            row[x] = acc / cnt as f32;
            if x >= r {
                acc -= src_row[x - r];
                cnt -= 1;
            }
        }
    });
    if is_cancelled(cancel) {
        return None;
    }
    // Vertical pass: slide a running column-sum window down the rows.
    let mut out = vec![0.0f32; w * h];
    let mut acc = vec![0.0f32; w];
    let mut cnt = 0usize;
    for y in 0..r.min(h) {
        for (a, v) in acc.iter_mut().zip(&tmp[y * w..][..w]) {
            *a += v;
        }
        cnt += 1;
    }
    for y in 0..h {
        if y % 16 == 0 && is_cancelled(cancel) {
            return None;
        }
        if y + r < h {
            for (a, v) in acc.iter_mut().zip(&tmp[(y + r) * w..][..w]) {
                *a += v;
            }
            cnt += 1;
        }
        let inv = 1.0 / cnt as f32;
        for (o, a) in out[y * w..][..w].iter_mut().zip(&acc) {
            *o = a * inv;
        }
        if y >= r {
            for (a, v) in acc.iter_mut().zip(&tmp[(y - r) * w..][..w]) {
                *a -= v;
            }
            cnt -= 1;
        }
    }
    if is_cancelled(cancel) {
        None
    } else {
        Some(out)
    }
}

#[cfg(test)]
#[path = "denoise_tests.rs"]
mod tests;
