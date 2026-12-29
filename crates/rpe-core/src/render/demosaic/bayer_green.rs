//! Noise-aware one-sided directional green interpolation for Bayer demosaic (#682).
use super::{direction::Candidates, plane_at, Frame, DEMOSAIC_NOISE, OUTSIDE, PAD};
use crate::denoise::NoiseModel;

pub(super) fn fill_green(
    frame: &Frame<'_>,
    data: &[f32],
    pv: &[f32],
    gains: [f32; 3],
    noise: NoiseModel,
    (x0, by0, pitch, bh): (usize, usize, usize, usize),
) -> Vec<f32> {
    let p = pitch as isize;
    let mut green = vec![0.0f32; bh * pitch];
    let green_first = plane_at(frame, x0.wrapping_sub(PAD), by0.wrapping_sub(PAD)) == 1;
    let mut candidates = Candidates::new(pitch, bh, green_first);
    for v in 4..bh - 4 {
        let sy = by0.wrapping_add(v).wrapping_sub(PAD);
        for u in 4..pitch - 4 {
            let i = v * pitch + u;
            let c0 = data[i];
            if c0 == OUTSIDE {
                continue;
            }
            let own = plane_at(frame, x0.wrapping_add(u).wrapping_sub(PAD), sy);
            if own == 1 {
                green[i] = c0;
                continue;
            }
            let g_own = gains[own];
            let at = |d: isize| data[i.wrapping_add_signed(d)];
            let (gl, gr, gu, gd) = (at(-1), at(1), at(-p), at(p));
            let green_curv = |m: f32, lo: f32, hi: f32| -> f32 {
                if m != OUTSIDE && lo != OUTSIDE && hi != OUTSIDE {
                    0.25 * (2. * m - lo - hi)
                } else {
                    0.
                }
            };
            let mut floor = 0.0f32;
            // One-sided noise-aware directional weights inside each axis (#682)
            // prevent diagonal steps from averaging across the boundary, while
            // bounding curvature overshoot by adjacent green curvature (#667).
            #[allow(clippy::too_many_arguments)]
            let axis_est = |a: f32,
                            b: f32,
                            lo: f32,
                            hi: f32,
                            g_lo3: f32,
                            g_hi3: f32,
                            gc1: f32,
                            gc2: f32,
                            fl: &mut f32|
             -> Option<f32> {
                if a == OUTSIDE || b == OUTSIDE {
                    return None;
                }
                let (amin, amax) = (a.min(b), a.max(b));
                *fl = (*fl).min(amin);
                let mut val = 0.5 * (a + b);
                if lo != OUTSIDE && hi != OUTSIDE {
                    let est_a = a + 0.5 * g_own * (c0 - lo);
                    let est_b = b + 0.5 * g_own * (c0 - hi);
                    val = if g_lo3 != OUTSIDE && g_hi3 != OUTSIDE {
                        let d_a = g_own * (c0 - lo).abs() + (a - g_lo3).abs();
                        let d_b = g_own * (c0 - hi).abs() + (b - g_hi3).abs();
                        let y_loc = 0.5 * (a.max(0.) + b.max(0.));
                        let sigma_raw = (noise.variance(y_loc) * (1.0 / DEMOSAIC_NOISE)).sqrt();
                        let eps = 2.8 * sigma_raw + 0.01 + 0.02 * y_loc;
                        let w_a = 1.0 / (d_a + eps);
                        let w_b = 1.0 / (d_b + eps);
                        (w_a * est_a + w_b * est_b) / (w_a + w_b)
                    } else {
                        0.5 * (est_a + est_b)
                    };
                    let hi_allow = gc1.max(0.).min(gc2.max(0.));
                    let lo_allow = (-gc1).max(0.).min((-gc2).max(0.));
                    val = val.clamp(amin - lo_allow, amax + hi_allow);
                }
                Some(val)
            };
            let gc_up = green_curv(gu, at(-p - 2), at(-p + 2));
            let gc_dn = green_curv(gd, at(p - 2), at(p + 2));
            let gc_lt = green_curv(gl, at(-2 * p - 1), at(2 * p - 1));
            let gc_rt = green_curv(gr, at(-2 * p + 1), at(2 * p + 1));
            let est_h = axis_est(
                gl,
                gr,
                at(-2),
                at(2),
                at(-3),
                at(3),
                gc_up,
                gc_dn,
                &mut floor,
            );
            let est_v = axis_est(
                gu,
                gd,
                at(-2 * p),
                at(2 * p),
                at(-3 * p),
                at(3 * p),
                gc_lt,
                gc_rt,
                &mut floor,
            );
            green[i] = match (est_h, est_v) {
                (Some(gh), Some(gv)) => {
                    let (gh, gv) = (gh.max(floor), gv.max(floor));
                    let level = 0.5 * (gh.max(0.) + gv.max(0.));
                    let variance = (noise.variance(level) / DEMOSAIC_NOISE).max(1e-12);
                    candidates.set(i, [gh, gv], g_own * c0, variance, pv[i]);
                    continue;
                }
                (Some(g), None) | (None, Some(g)) => g.max(floor),
                (None, None) => {
                    let valid: Vec<f32> = [gl, gr, gu, gd]
                        .into_iter()
                        .filter(|&v| v != OUTSIDE)
                        .collect();
                    let fl = valid.iter().copied().fold(0.0f32, f32::min);
                    if valid.is_empty() {
                        0.
                    } else {
                        (valid.iter().sum::<f32>() / valid.len() as f32).max(fl)
                    }
                }
            };
        }
    }
    candidates.choose(&mut green);
    green
}
