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
            let smoothed = [
                (y_pix + cr) / p.wb[0],
                y_pix - (cr + cb) / 2.0,
                (y_pix + cb) / p.wb[1],
            ];
            let s = self.color_strength;
            cam = [
                (cam[0] + (smoothed[0] - cam[0]) * s).max(0.0),
                (cam[1] + (smoothed[1] - cam[1]) * s).max(0.0),
                (cam[2] + (smoothed[2] - cam[2]) * s).max(0.0),
            ];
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
fn box_blur(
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
fn guided_filter(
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
mod tests {
    use super::*;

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

        let cr = planes.sample_plane(&planes.default_cr, 43, 57);
        let cb = planes.sample_plane(&planes.default_cb, 43, 57);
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
}
