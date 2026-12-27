//! Recover fine detail in V2.0, exactly as released in Spiteroom 0.6.0.
//!
//! Frozen: read `docs/V2_VERSIONS.md` before changing this file, `phases`,
//! `fill_tiled` or `bayer_chroma.rs`.
use super::{
    bayer::chroma, fill_tiled, is_cancelled, neutral_gains, phases, roi, Frame, BAND, OUTSIDE,
};
use crate::DecodedRaw;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

pub(super) fn fill(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    region: (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    if frame.bayer {
        fill_bayer(frame, raw, region, cam, cancel)
    } else {
        fill_tiled::<6>(frame, raw, region, cam, cancel, &phases(frame, region.2))
    }
}

/// Padding around each band for: 5x5 directional energy (+2), 3x3 orientation
/// smoothing (+1), 3x3 directional color-difference (+1), 3x3 luminance-guided
/// false-color filter (+1), and stride-6 Nyquist beat moire suppression (+6) => 11 (12 for margin).
const PAD: usize = 12;

#[inline]
fn plane_at(frame: &Frame<'_>, x: usize, y: usize) -> usize {
    frame.cfa_plane[(y & 1) * 2 + (x & 1)]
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
            let green_curv = |m: f32, lo: f32, hi: f32| -> f32 {
                if m != OUTSIDE && lo != OUTSIDE && hi != OUTSIDE {
                    0.25 * (2. * m - lo - hi)
                } else {
                    0.
                }
            };
            let mut floor = 0.0f32;
            // Bound 5-tap same-plane curvature overshoot by same-sign measured
            // green curvature in both adjacent rows/cols (#667): clamps diagonal
            // step edges cleanly inside [a, b] while keeping coherent 2-3 px ridges.
            let axis_est = |a: f32,
                            b: f32,
                            lo: f32,
                            hi: f32,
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
                    val += 0.25 * g_own * (2. * c0 - lo - hi);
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
            let est_h = axis_est(gl, gr, at(-2), at(2), gc_up, gc_dn, &mut floor);
            let est_v = axis_est(gu, gd, at(-2 * p), at(2 * p), gc_lt, gc_rt, &mut floor);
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
    chroma::filter_color_diffs(data, &cd_r, &cd_b, (pitch, bh))
}

fn fill_bayer(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x0, y0, w): (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let gains = neutral_gains(raw);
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
            let band_chroma = chroma::BandChroma::build(&green, [&fc_r, &fc_b], (pitch, bh));

            let mut checks = chroma::RowChecks::default();
            for (v, row) in rows.chunks_mut(w).enumerate() {
                if is_cancelled(cancel) {
                    return None;
                }
                let row_start = (v + PAD) * pitch + PAD;
                checks.fill(
                    &data,
                    &green,
                    [&fc_r, &fc_b],
                    &band_chroma,
                    (row_start, w, pitch),
                );
                let sy = by0 + v;
                for (u, pixel) in row.iter_mut().enumerate() {
                    let i = row_start + u;
                    let c0 = data[i];
                    let sx = x0 + u;
                    let own = plane_at(frame, sx, sy);
                    let (dr, db) =
                        chroma::refine_pixel(&data, &green, &fc_r, &fc_b, i, pitch, (&checks, u));
                    let mut fl = [0.0f32; 3];
                    let rows_around = if checks.negative[u] { -1isize..2 } else { 0..0 };
                    for dy in rows_around {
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
