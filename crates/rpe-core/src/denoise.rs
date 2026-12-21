//! Prepared data and settings-dependent application for the global Color and
//! Luminance noise-reduction controls.
//!
//! The settings-free render head retains full-roi quarter-resolution raw
//! `Y/Cr/Cb` planes plus the exact legacy Color-25 filtered Cr/Cb targets.
//! The tail applies the chosen amounts: Color 0 bypasses recombination, 25
//! reuses the legacy targets byte-for-byte, values above 25 build one stronger
//! target per render, and positive Luminance builds one filtered Y target.
//! No full-resolution duplicate camera buffer is allocated.
//!
//! Both controls run in as-shot-neutralized linear camera RGB before white
//! balance/exposure. Color preserves luminance; Luminance adds an equal delta
//! to neutralized R/G/B and therefore preserves chroma except where output must
//! clamp nonnegative.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::calibration::Calibration;

mod chroma;
mod xtrans;
pub(crate) use chroma::Tuning as ChromaTuning;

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
    /// As-shot WB gains `[r, b]` (relative to green). In raw camera RGB the
    /// neutral axis is *not* R=G=B — a gray object sits at ~(1/wbr, 1, 1/wbb)
    /// — so decomposing there misfiles luma noise as chroma (it then becomes
    /// Lab chroma noise once real WB multiplies the channels apart) and, on
    /// saturated content, real luminance structure as chroma (which
    /// smoothing would destroy). Scaling R/B by the **as-shot** gains first
    /// aligns grays with the Y axis while staying edit-invariant (the gains
    /// are metadata, not a develop setting), so the pass remains cacheable
    /// pre-WB (#83).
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

    /// Build raw planes and exact legacy Color-25 targets for `roi` (mosaic
    /// coords). `sample` block-averages linear camera RGB at a mosaic position;
    /// `wb` is the as-shot `[r, b]` gain relative to green. `None` means the
    /// work was cancelled.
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
        let default_cr = guided_filter(&y, &raw_cr, qw, qh, radius, eps, cancel)?;
        let default_cb = guided_filter(&y, &raw_cb, qw, qh, radius, eps, cancel)?;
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
            wb,
        })
    }

    #[inline]
    fn sample_plane(&self, plane: &[f32], x: usize, y: usize) -> f32 {
        // Plane sample (i, j) is the mean of full-res pixels
        // [4i, 4i+3] × [4j, 4j+3], centered at (4i + 1.5, 4j + 1.5).
        let u = (((x - self.x0) as f32 - 1.5) / SCALE as f32).clamp(0.0, (self.qw - 1) as f32);
        let v = (((y - self.y0) as f32 - 1.5) / SCALE as f32).clamp(0.0, (self.qh - 1) as f32);
        let (i0, j0) = (u as usize, v as usize);
        let (i1, j1) = ((i0 + 1).min(self.qw - 1), (j0 + 1).min(self.qh - 1));
        let (fu, fv) = (u - i0 as f32, v - j0 as f32);
        let top = plane[j0 * self.qw + i0] * (1.0 - fu) + plane[j0 * self.qw + i1] * fu;
        let bot = plane[j1 * self.qw + i0] * (1.0 - fu) + plane[j1 * self.qw + i1] * fu;
        top * (1.0 - fv) + bot * fv
    }
}

pub(crate) fn effective_color_amount(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        25.0
    }
}

pub(crate) fn effective_luma_amount(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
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
    stronger_cr: Option<Vec<f32>>,
    stronger_cb: Option<Vec<f32>>,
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
        if is_cancelled(cancel) {
            return None;
        }
        let color_amount = effective_color_amount(color_nr);
        let luma_amount = effective_luma_amount(luma_nr);
        let base = calib.chroma_nr_strength.clamp(0.0, 1.0);

        let (stronger_cr, stronger_cb) = if color_amount > 25.0 && base > 0.0 {
            let scale = color_amount / 25.0;
            let radius = (calib.chroma_nr_radius * scale).round().max(1.0) as usize;
            let eps = (calib.chroma_nr_epsilon * scale).max(1e-8);
            let cr = guided_filter(
                &planes.y,
                &planes.raw_cr,
                planes.qw,
                planes.qh,
                radius,
                eps,
                cancel,
            )?;
            let cb = guided_filter(
                &planes.y,
                &planes.raw_cb,
                planes.qw,
                planes.qh,
                radius,
                eps,
                cancel,
            )?;
            (Some(cr), Some(cb))
        } else {
            (None, None)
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
            stronger_cr,
            stronger_cb,
            luma_amount,
            luma_target,
        })
    }

    /// With full Color correction, blend a negative sample p from black
    /// toward the denoised endpoint. Subtracting the weighted DCT delta
    /// b*D later gives max(0, b*p - b*D) = b*max(0, p-D). As Color tends
    /// to zero, retain the original signed sample for the Luma-only path.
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
            let cr_plane = self.stronger_cr.as_deref().unwrap_or(&p.default_cr);
            let cb_plane = self.stronger_cb.as_deref().unwrap_or(&p.default_cb);
            let cr = p.sample_plane(cr_plane, x, y);
            let cb = p.sample_plane(cb_plane, x, y);
            let (rn, bn) = (cam[0] * p.wb[0], cam[2] * p.wb[1]);
            let y_pix = (rn + 2.0 * cam[1] + bn) / 4.0;
            let [cr, cb] = match &self.edge_guard {
                Some(guard) => guard.refine(
                    p,
                    (x - p.x0, y - p.y0),
                    [y_pix, rn - y_pix, bn - y_pix],
                    guard.align_target(p, (x, y), y_pix, [cr_plane, cb_plane], [cr, cb]),
                ),
                None => [cr, cb],
            };
            let smoothed = [
                (y_pix + cr) / p.wb[0],
                y_pix - (cr + cb) / 2.0,
                (y_pix + cb) / p.wb[1],
            ];
            let s = self.color_strength;
            cam = std::array::from_fn(|i| cam[i] + (smoothed[i] - cam[i]) * s);
            if self.negative_weight == 0. {
                cam = cam.map(|v| v.max(0.));
            } else if self.negative_weight < 1. {
                cam = cam.map(|v| if v < 0. { v * self.negative_weight } else { v });
            }
        }

        if let Some(target) = &self.luma_target {
            let target_y = p.sample_plane(target, x, y);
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
    // Vertical pass: one running window of column sums, slid down the rows —
    // sequential but cache-friendly (row-major adds/removes whole rows).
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

/// He et al.'s guided filter: smooth `src` while keeping the edges `guide`
/// can see. Locally fits `q ≈ a·guide + b` over each `(2r+1)²` window; where
/// the guide varies well above `eps` the fit follows it (edges survive),
/// where it's flat the output collapses to the window mean (noise dies).
pub(crate) fn guided_filter(
    guide: &[f32],
    src: &[f32],
    w: usize,
    h: usize,
    r: usize,
    eps: f32,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    let mul = |left: &[f32], right: &[f32]| -> Option<Vec<f32>> {
        let mut out = Vec::with_capacity(left.len());
        for (i, (&x, &y)) in left.iter().zip(right).enumerate() {
            if i % 4096 == 0 && is_cancelled(cancel) {
                return None;
            }
            out.push(x * y);
        }
        Some(out)
    };
    let mean_i = box_blur(guide, w, h, r, cancel)?;
    let mean_p = box_blur(src, w, h, r, cancel)?;
    let ii = mul(guide, guide)?;
    let corr_ii = box_blur(&ii, w, h, r, cancel)?;
    let ip = mul(guide, src)?;
    let corr_ip = box_blur(&ip, w, h, r, cancel)?;

    let mut a = vec![0.0f32; w * h];
    let mut b = vec![0.0f32; w * h];
    for i in 0..w * h {
        if i % 4096 == 0 && is_cancelled(cancel) {
            return None;
        }
        let var = (corr_ii[i] - mean_i[i] * mean_i[i]).max(0.0);
        let cov = corr_ip[i] - mean_i[i] * mean_p[i];
        a[i] = cov / (var + eps);
        b[i] = mean_p[i] - a[i] * mean_i[i];
    }
    let mean_a = box_blur(&a, w, h, r, cancel)?;
    let mean_b = box_blur(&b, w, h, r, cancel)?;
    let mut out = Vec::with_capacity(w * h);
    for i in 0..w * h {
        if i % 4096 == 0 && is_cancelled(cancel) {
            return None;
        }
        out.push(mean_a[i] * guide[i] + mean_b[i]);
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
