//! Narrowband Nyquist luma-aliasing estimation and variance inflation for V2
//! Bayer Color NR (#668).
//!
//! Fine repeating patterns near sensor Nyquist (e.g. feather barbs with period
//! 2.1–2.4 px) beat against the 2×2 Bayer grid into 15–25 px false-color waves.
//! Rather than blindly widening chroma blur, we measure raw green alternating
//! second differences per quarter-res cell, subtract expected shot/read noise,
//! pool across one beat envelope cycle (±3 quarter-res cells = ±12 px on the
//! anchored 4 px ROI grid), and treat the resulting amplitude as extra chroma
//! variance.

use rayon::prelude::*;

use super::{box_blur, is_cancelled, AtomicBool, DenoisePlanes, SCALE};

/// Expected alternating-green noise floor in normalized linear camera units.
/// Real raw green noise `σ_g` is much smaller than `chroma_variance.sqrt()`
/// (which is calibrated as a Color NR rejection threshold), so basing the floor
/// directly on sensor shot+read noise separates fine dark-feather Nyquist barbs
/// (ISO 100–400) from pure sensor noise and high-ISO grain (ISO 3200–12800).
#[inline]
fn noise_floor(sensitivity: f32, y: f32) -> f32 {
    0.0020 * sensitivity.sqrt() * (y.max(0.0) + 0.005).sqrt()
}

/// Quarter-res pooling radius (±3 cells = 7×7 = 28×28 full-res px), spanning a
/// full 15–25 px beat envelope cycle while preserving exact crop == full-export
/// identity on the anchored full-ROI grid.
const POOL_RADIUS: usize = 3;

/// Variance inflation scale: `var_nyq = (K_NYQ * A_nyq)^2`.
/// Because `alternating_green` averages `0.25 * min(|d0|, |dm|, |dp|)` across
/// beat-envelope zeros while WB gains amplify R/B by ~2×, aliased chroma
/// amplitude is roughly 5–9× the pooled alternating green mean.
pub(super) const K_NYQ: f32 = 4.5;

/// Strictly alternating 3-tap second difference along a 5-sample 1D line of
/// measured Bayer green samples. Returns `0` on steps, ramps, and smooth
/// curves where consecutive second differences do not alternate signs.
#[inline]
pub(crate) fn alternating_green(g_m2: f32, g_m1: f32, g0: f32, g_p1: f32, g_p2: f32) -> f32 {
    let d0 = 2.0 * g0 - g_m1 - g_p1;
    let dm = 2.0 * g_m1 - g_m2 - g0;
    let dp = 2.0 * g_p1 - g0 - g_p2;
    if d0 * dm < 0.0 && d0 * dp < 0.0 {
        0.25 * d0.abs().min(dm.abs()).min(dp.abs())
    } else {
        0.0
    }
}

/// Build the pooled, noise-subtracted quarter-res Nyquist amplitude plane for
/// `planes`. `sample_cell(mx, my)` returns the mean raw alternating green
/// amplitude over the green sites in the `4×4` cell starting at `(mx, my)`.
pub(crate) fn build_plane(
    planes: &DenoisePlanes,
    iso: Option<u32>,
    sample_cell: impl Fn(usize, usize) -> f32 + Sync,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    if is_cancelled(cancel) {
        return None;
    }
    let (qw, qh) = (planes.qw, planes.qh);
    let sensitivity = (iso.unwrap_or(400) as f32 / 100.0).clamp(1.0, 256.0);
    let mut raw = vec![0.0f32; qw * qh];
    let mut noise = vec![0.0f32; qw * qh];
    raw.par_chunks_mut(qw)
        .zip(noise.par_chunks_mut(qw))
        .enumerate()
        .for_each(|(j, (rr, nr))| {
            if is_cancelled(cancel) {
                return;
            }
            let my = planes.y0 + j * SCALE;
            let y_row = &planes.y[j * qw..(j + 1) * qw];
            for i in 0..qw {
                rr[i] = sample_cell(planes.x0 + i * SCALE, my);
                nr[i] = noise_floor(sensitivity, y_row[i]);
            }
        });
    if is_cancelled(cancel) {
        return None;
    }
    let pooled_raw = box_blur(&raw, qw, qh, POOL_RADIUS, cancel)?;
    let pooled_noise = box_blur(&noise, qw, qh, POOL_RADIUS, cancel)?;
    let mut out = vec![0.0f32; qw * qh];
    for ((o, r), n) in out.iter_mut().zip(pooled_raw).zip(pooled_noise) {
        *o = (r - n).max(0.0);
    }
    Some(out)
}

#[inline]
pub(super) fn amplitude(p: &DenoisePlanes, k: usize) -> f32 {
    p.nyquist.get(k).copied().unwrap_or(0.0)
}

#[inline]
pub(super) fn extra_variance(p: &DenoisePlanes, k: usize) -> f32 {
    let a = amplitude(p, k);
    (K_NYQ * a) * (K_NYQ * a)
}

#[inline]
pub(super) fn extra_variance_xy(p: &DenoisePlanes, x: usize, y: usize) -> f32 {
    if p.nyquist.is_empty() {
        return 0.0;
    }
    let ix = (x / SCALE).min(p.qw - 1);
    let iy = (y / SCALE).min(p.qh - 1);
    extra_variance(p, iy * p.qw + ix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::Calibration;

    #[test]
    fn alternating_green_detects_nyquist_and_rejects_steps_and_ramps() {
        // Pure Nyquist oscillation (+A, -A, +A, -A, +A) recovers exact A.
        let a = 0.08f32;
        let got = alternating_green(0.3 + a, 0.3 - a, 0.3 + a, 0.3 - a, 0.3 + a);
        assert!((got - a).abs() < 1e-6, "got={got} expected={a}");

        // Sharp step edge: must return 0.
        assert_eq!(alternating_green(0.1, 0.1, 0.8, 0.8, 0.8), 0.0);
        assert_eq!(alternating_green(0.1, 0.1, 0.1, 0.8, 0.8), 0.0);

        // Smooth quadratic curve (same-sign curvature): must return 0.
        assert_eq!(alternating_green(0.0, 0.1, 0.3, 0.6, 1.0), 0.0);
    }

    #[test]
    fn build_plane_rejects_white_noise() {
        let (w, h) = (64usize, 64usize);
        let calib = Calibration::default();
        let mut p =
            DenoisePlanes::build((0, 0, w, h), [1.0, 1.0], &calib, |_, _| [0.2; 3], None).unwrap();
        // Deterministic pseudo-Gaussian white noise at ISO 1600 (~sigma = 0.003).
        let sens = 16.0f32;
        let sigma = noise_floor(sens, 0.2) * 0.65;
        let raw_px = |x: usize, y: usize| -> f32 {
            let mut s = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663);
            let mut sum = 0.0f32;
            for _ in 0..4 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                sum += ((s >> 8) as f32) / (1u32 << 24) as f32 - 0.5;
            }
            0.2 + sum * (12.0f32 / 4.0).sqrt() * sigma
        };
        let nyq = build_plane(
            &p,
            Some(1600),
            |mx, my| {
                let mut acc = 0.0f32;
                let mut cnt = 0.0f32;
                for dy in 0..4 {
                    for dx in 0..4 {
                        let (x, y) = (mx + dx, my + dy);
                        if (x + y) % 2 == 1 && x >= 2 && y >= 2 && x + 2 < w && y + 2 < h {
                            let a1 = alternating_green(
                                raw_px(x - 2, y - 2),
                                raw_px(x - 1, y - 1),
                                raw_px(x, y),
                                raw_px(x + 1, y + 1),
                                raw_px(x + 2, y + 2),
                            );
                            let a2 = alternating_green(
                                raw_px(x - 2, y + 2),
                                raw_px(x - 1, y + 1),
                                raw_px(x, y),
                                raw_px(x + 1, y - 1),
                                raw_px(x + 2, y - 2),
                            );
                            acc += a1.max(a2);
                            cnt += 1.0;
                        }
                    }
                }
                if cnt > 0.0 {
                    acc / cnt
                } else {
                    0.0
                }
            },
            None,
        )
        .unwrap();
        let max_noise_nyq = nyq.iter().copied().fold(0.0f32, f32::max);
        assert!(
            max_noise_nyq < 1e-4,
            "white noise must be suppressed by noise floor, got max={max_noise_nyq}"
        );
        p.set_nyquist(nyq);
        assert!(extra_variance(&p, 0) < 1e-8);
    }
}
