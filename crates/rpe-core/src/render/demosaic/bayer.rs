//! Directional Bayer V2 edge-aware demosaic with smoothed H/V orientation,
//! diagonal color-difference interpolation, and Nyquist false-color suppression (#648).
use super::{is_cancelled, roi, Frame, BAND, OUTSIDE};
use crate::DecodedRaw;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Padding around each band for: 5x5 directional energy (+2), 3x3 orientation
/// smoothing (+1), 3x3 directional color-difference (+1), 3x3 false-color
/// median (+1), and stride-2 Nyquist moire suppression (+2) => 7 (8 for margin).
const PAD: usize = 8;

#[inline]
fn plane_at(frame: &Frame<'_>, x: usize, y: usize) -> usize {
    frame.cfa_plane[(y & 1) * 2 + (x & 1)]
}

#[inline]
fn median9(mut v: [f32; 9]) -> f32 {
    v.sort_unstable_by(f32::total_cmp);
    v[4]
}

fn fill_orientation(
    frame: &Frame<'_>,
    data: &[f32],
    gains: [f32; 3],
    (x0, by0, pitch, bh): (usize, usize, usize, usize),
) -> Vec<f32> {
    let len = bh * pitch;
    let p = pitch as isize;
    let mut raw_pv = vec![0.5f32; len];
    for v in 2..bh - 2 {
        let sy = (by0 + v).wrapping_sub(PAD);
        for u in 2..pitch - 2 {
            let i = v * pitch + u;
            let c0 = data[i];
            if c0 == OUTSIDE {
                continue;
            }
            let sx = (x0 + u).wrapping_sub(PAD);
            let g0 = gains[plane_at(frame, sx, sy)];
            let gh = gains[plane_at(frame, sx.wrapping_add(1), sy)];
            let gv = gains[plane_at(frame, sx, sy.wrapping_add(1))];
            let gd = gains[plane_at(frame, sx.wrapping_add(1), sy.wrapping_add(1))];
            let at = |d: isize| data[i.wrapping_add_signed(d)];
            let diff = |a: f32, b: f32, sc: f32| {
                if a != OUTSIDE && b != OUTSIDE {
                    sc * (a - b).abs()
                } else {
                    0.
                }
            };
            let curv = |a: f32, m: f32, b: f32, sc: f32| {
                if a != OUTSIDE && m != OUTSIDE && b != OUTSIDE {
                    sc * (2. * m - a - b).abs()
                } else {
                    0.
                }
            };
            let dh = diff(at(-1), at(1), gh)
                + 0.5 * curv(at(-2), c0, at(2), g0)
                + 0.5 * (diff(at(-p - 1), at(-p + 1), gd) + diff(at(p - 1), at(p + 1), gd))
                + 0.25
                    * (curv(at(-p - 2), at(-p), at(-p + 2), gv)
                        + curv(at(p - 2), at(p), at(p + 2), gv));
            let dv = diff(at(-p), at(p), gv)
                + 0.5 * curv(at(-2 * p), c0, at(2 * p), g0)
                + 0.5 * (diff(at(-p - 1), at(p - 1), gd) + diff(at(-p + 1), at(p + 1), gd))
                + 0.25
                    * (curv(at(-2 * p - 1), at(-1), at(2 * p - 1), gh)
                        + curv(at(-2 * p + 1), at(1), at(2 * p + 1), gh));
            let (dh2, dv2) = (dh * dh + 1e-7, dv * dv + 1e-7);
            raw_pv[i] = dh2 / (dh2 + dv2);
        }
    }
    let mut pv = vec![0.5f32; len];
    for v in 3..bh - 3 {
        let row = v * pitch;
        for u in 3..pitch - 3 {
            let i = row + u;
            pv[i] = (4. * raw_pv[i]
                + 2. * (raw_pv[i - 1] + raw_pv[i + 1] + raw_pv[i - pitch] + raw_pv[i + pitch])
                + raw_pv[i - pitch - 1]
                + raw_pv[i - pitch + 1]
                + raw_pv[i + pitch - 1]
                + raw_pv[i + pitch + 1])
                * (1. / 16.);
        }
    }
    pv
}

fn fill_green(
    frame: &Frame<'_>,
    data: &[f32],
    pv: &[f32],
    gains: [f32; 3],
    (x0, by0, pitch, bh): (usize, usize, usize, usize),
) -> Vec<f32> {
    let p = pitch as isize;
    let mut green = vec![0.0f32; bh * pitch];
    for v in 4..bh - 4 {
        let sy = (by0 + v).wrapping_sub(PAD);
        for u in 4..pitch - 4 {
            let i = v * pitch + u;
            let c0 = data[i];
            if c0 == OUTSIDE {
                continue;
            }
            let own = plane_at(frame, (x0 + u).wrapping_sub(PAD), sy);
            if own == 1 {
                green[i] = c0;
                continue;
            }
            let g_own = gains[own];
            let at = |d: isize| data[i.wrapping_add_signed(d)];
            let (gl, gr, gu, gd) = (at(-1), at(1), at(-p), at(p));
            let mut floor = 0.0f32;
            let axis_est = |a: f32, b: f32, lo: f32, hi: f32, fl: &mut f32| -> Option<f32> {
                if a == OUTSIDE || b == OUTSIDE {
                    return None;
                }
                *fl = (*fl).min(a).min(b);
                let mut val = 0.5 * (a + b);
                if lo != OUTSIDE && hi != OUTSIDE {
                    val += 0.25 * g_own * (2. * c0 - lo - hi);
                }
                Some(val)
            };
            let est_h = axis_est(gl, gr, at(-2), at(2), &mut floor);
            let est_v = axis_est(gu, gd, at(-2 * p), at(2 * p), &mut floor);
            green[i] = match (est_h, est_v) {
                (Some(gh), Some(gv)) => {
                    let q = pv[i];
                    let wv = (q * q) / (q * q + (1. - q) * (1. - q));
                    (gh + wv * (gv - gh)).max(floor)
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
    green
}

fn fill_color_diffs(
    frame: &Frame<'_>,
    data: &[f32],
    green: &[f32],
    gains: [f32; 3],
    (x0, by0, pitch, bh): (usize, usize, usize, usize),
) -> [Vec<f32>; 2] {
    let p = pitch as isize;
    let len = bh * pitch;
    let mut cd_r = vec![0.0f32; len];
    let mut cd_b = vec![0.0f32; len];
    for v in 5..bh - 5 {
        let sy = (by0 + v).wrapping_sub(PAD);
        for u in 5..pitch - 5 {
            let i = v * pitch + u;
            let c0 = data[i];
            if c0 == OUTSIDE {
                continue;
            }
            let sx = (x0 + u).wrapping_sub(PAD);
            let own = plane_at(frame, sx, sy);
            let gi = green[i];
            let pair_diff = |o1: isize, o2: isize, gc: f32| -> f32 {
                let (mut sum, mut tot) = (0., 0.);
                for off in [o1, o2] {
                    let j = i.wrapping_add_signed(off);
                    if data[j] != OUTSIDE {
                        let wt = 1. / (0.02 + (green[j] - gi).abs());
                        sum += wt * (gc * data[j] - green[j]);
                        tot += wt;
                    }
                }
                if tot > 0. {
                    sum / tot
                } else {
                    0.
                }
            };
            let diag_diff = |gc: f32| -> f32 {
                let (nw, ne, sw, se) = (i - pitch - 1, i - pitch + 1, i + pitch - 1, i + pitch + 1);
                let d_main = if data[nw] != OUTSIDE && data[se] != OUTSIDE {
                    gc * (data[nw] - data[se]).abs() + (green[nw] - green[se]).abs()
                } else {
                    1.
                };
                let d_anti = if data[ne] != OUTSIDE && data[sw] != OUTSIDE {
                    gc * (data[ne] - data[sw]).abs() + (green[ne] - green[sw]).abs()
                } else {
                    1.
                };
                let (wm, wa) = (1. / (0.01 + d_main).powi(2), 1. / (0.01 + d_anti).powi(2));
                let (mut sum, mut tot) = (0., 0.);
                for (j, wd) in [(nw, wm), (se, wm), (ne, wa), (sw, wa)] {
                    if data[j] != OUTSIDE {
                        let wt = wd / (0.02 + (green[j] - gi).abs());
                        sum += wt * (gc * data[j] - green[j]);
                        tot += wt;
                    }
                }
                if tot > 0. {
                    sum / tot
                } else {
                    0.
                }
            };
            match own {
                0 => {
                    cd_r[i] = gains[0] * c0 - gi;
                    cd_b[i] = diag_diff(gains[2]);
                }
                2 => {
                    cd_b[i] = gains[2] * c0 - gi;
                    cd_r[i] = diag_diff(gains[0]);
                }
                _ => {
                    if plane_at(frame, sx.wrapping_add(1), sy) == 0 {
                        cd_r[i] = pair_diff(-1, 1, gains[0]);
                        cd_b[i] = pair_diff(-p, p, gains[2]);
                    } else {
                        cd_b[i] = pair_diff(-1, 1, gains[2]);
                        cd_r[i] = pair_diff(-p, p, gains[0]);
                    }
                }
            }
        }
    }
    let mut fc_r = cd_r.clone();
    let mut fc_b = cd_b.clone();
    for v in 6..bh - 6 {
        for u in 6..pitch - 6 {
            let i = v * pitch + u;
            if data[i] == OUTSIDE
                || data[i - pitch - 1] == OUTSIDE
                || data[i - pitch + 1] == OUTSIDE
                || data[i + pitch - 1] == OUTSIDE
                || data[i + pitch + 1] == OUTSIDE
            {
                continue;
            }
            let s9 = |buf: &[f32]| -> [f32; 9] {
                let mut out = [0.0f32; 9];
                for dy in 0..3 {
                    let row = (v + dy - 1) * pitch + u - 1;
                    out[dy * 3..dy * 3 + 3].copy_from_slice(&buf[row..row + 3]);
                }
                out
            };
            fc_r[i] = median9(s9(&cd_r));
            fc_b[i] = median9(s9(&cd_b));
        }
    }
    [fc_r, fc_b]
}

/// Fill `cam` for a Bayer (`2x2` CFA) sensor (#648).
pub(super) fn fill(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x0, y0, w): (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let wb = raw.metadata.wb_coeffs;
    let gain = |c: usize| {
        let g = wb[c] / wb[1];
        if g.is_finite() && g > 0. {
            g.clamp(0.1, 10.)
        } else {
            1.
        }
    };
    let gains = [gain(0), 1., gain(2)];
    let pitch = w + 2 * PAD;
    let p = pitch as isize;

    cam.par_chunks_mut(w * BAND)
        .enumerate()
        .try_for_each(|(band, rows)| {
            if is_cancelled(cancel) {
                return None;
            }
            let by0 = y0 + band * BAND;
            let bh = rows.len() / w + 2 * PAD;
            let mut data = vec![OUTSIDE; bh * pitch];
            for v in 0..bh {
                let sy = (by0 + v).wrapping_sub(PAD);
                if !(ry..ry + rh).contains(&sy) {
                    continue;
                }
                for u in 0..pitch {
                    let sx = (x0 + u).wrapping_sub(PAD);
                    if (rx..rx + rw).contains(&sx) {
                        data[v * pitch + u] = frame.signed_at(sx, sy);
                    }
                }
            }
            let dims = (x0, by0, pitch, bh);
            let pv = fill_orientation(frame, &data, gains, dims);
            let green = fill_green(frame, &data, &pv, gains, dims);
            let [fc_r, fc_b] = fill_color_diffs(frame, &data, &green, gains, dims);

            for (v, row) in rows.chunks_mut(w).enumerate() {
                if is_cancelled(cancel) {
                    return None;
                }
                let sy = by0 + v;
                for (u, pixel) in row.iter_mut().enumerate() {
                    let i = (v + PAD) * pitch + u + PAD;
                    let c0 = data[i];
                    let sx = x0 + u;
                    let own = plane_at(frame, sx, sy);
                    let (mut dr, mut db) = (fc_r[i], fc_b[i]);
                    if data[i - 2 * pitch - 2] != OUTSIDE
                        && data[i - 2 * pitch + 2] != OUTSIDE
                        && data[i + 2 * pitch - 2] != OUTSIDE
                        && data[i + 2 * pitch + 2] != OUTSIDE
                    {
                        let alt = |s: usize| {
                            let l0 = (2. * green[i] - green[i - s] - green[i + s]).abs();
                            let ll = (2. * green[i - s] - green[i - 2 * s] - green[i]).abs();
                            let lr = (2. * green[i + s] - green[i] - green[i + 2 * s]).abs();
                            l0.min(ll).min(lr)
                        };
                        let g_ref = green[i].max(0.05);
                        let step_c = [2usize, 2 * pitch].into_iter().fold(0.0f32, |m, s| {
                            m.max((fc_r[i - s] - fc_r[i + s]).abs())
                                .max((fc_b[i - s] - fc_b[i + s]).abs())
                        });
                        let no_macro = 1. - super::smoothstep(0.20, 0.45, step_c);
                        let w =
                            super::smoothstep(0.03 * g_ref, 0.14 * g_ref, alt(1).max(alt(pitch)))
                                * no_macro;
                        if w > 0. {
                            let avg9 = |buf: &[f32]| -> f32 {
                                [-2isize, 0, 2]
                                    .into_iter()
                                    .map(|dy| {
                                        let r = i.wrapping_add_signed(dy * p);
                                        buf[r - 2] + buf[r] + buf[r + 2]
                                    })
                                    .sum::<f32>()
                                    * (1. / 9.)
                            };
                            dr += w * (avg9(&fc_r) - dr);
                            db += w * (avg9(&fc_b) - db);
                        }
                    }
                    let mut fl = [0.0f32; 3];
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            let val = data[i.wrapping_add_signed(dy * p + dx)];
                            if val != OUTSIDE && val < 0. {
                                let pl = plane_at(
                                    frame,
                                    sx.wrapping_add_signed(dx),
                                    sy.wrapping_add_signed(dy),
                                );
                                fl[pl] = fl[pl].min(val);
                            }
                        }
                    }
                    *pixel = match own {
                        1 => [
                            ((c0 + dr) / gains[0]).max(fl[0]),
                            c0,
                            ((c0 + db) / gains[2]).max(fl[2]),
                        ],
                        0 => {
                            let g = (gains[0] * c0 - dr).max(fl[1]);
                            [c0, g, ((g + db) / gains[2]).max(fl[2])]
                        }
                        _ => {
                            let g = (gains[2] * c0 - db).max(fl[1]);
                            [((g + dr) / gains[0]).max(fl[0]), g, c0]
                        }
                    };
                }
            }
            Some(())
        })
}
