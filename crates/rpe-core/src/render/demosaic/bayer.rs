//! Directional Bayer V2 edge-aware demosaic with smoothed H/V orientation,
//! diagonal color-difference interpolation, and Nyquist false-color suppression (#648).
use super::{is_cancelled, roi, Frame, BAND, OUTSIDE};
use crate::{denoise::NoiseModel, DecodedRaw};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

#[path = "bayer_carrier.rs"]
mod carrier;
#[path = "bayer_chroma.rs"]
pub(super) mod chroma;
#[path = "bayer_direction.rs"]
mod direction;
#[path = "bayer_green.rs"]
mod green;
#[path = "bayer_sample.rs"]
mod sample;
#[cfg(test)]
#[path = "bayer_tests.rs"]
mod tests;

/// Padding around each band for: 5x5 directional energy (+2), 3x3 orientation
/// smoothing (+1), 3x3 directional color-difference (+1), 3x3 luminance-guided
/// false-color filter (+1), and stride-6 Nyquist beat moire suppression (+6) => 11 (12 for margin),
/// plus the finished pixels around each output pixel that the last two filters read.
const PAD: usize = 12 + MARGIN;
/// The choice of direction needs more pixels, but only until green is filled in.
const LEAD: usize = direction::REACH;
const MARGIN: usize = carrier::MARGIN + sample::REACH;
/// The noise model describes finished brightness. One raw sample has more.
const DEMOSAIC_NOISE: f32 = 0.64;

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
        let sy = by0.wrapping_add(v).wrapping_sub(PAD);
        for u in 2..pitch - 2 {
            let i = v * pitch + u;
            let c0 = data[i];
            if c0 == OUTSIDE {
                continue;
            }
            let sx = x0.wrapping_add(u).wrapping_sub(PAD);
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

/// Fill `cam` for a Bayer (`2x2` CFA) sensor (#648).
pub(super) fn fill(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x0, y0, w): (usize, usize, usize),
    noise: NoiseModel,
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    fill_rows(frame, raw, (x0, y0, w), noise, cam, cancel, BAND)
}

pub(super) fn fill_rows(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x0, y0, w): (usize, usize, usize),
    noise: NoiseModel,
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
    max_rows: usize,
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let gains = super::neutral_gains(raw);
    let pitch = w + 2 * PAD;
    let p = pitch as isize;
    let expected = noise.at_most_prior(raw.metadata.iso);

    cam.par_chunks_mut(w * max_rows)
        .enumerate()
        .try_for_each(|(band, rows)| {
            if is_cancelled(cancel) {
                return None;
            }
            let by0 = y0 + band * max_rows;
            let bh = rows.len() / w + 2 * PAD;
            let (wide, tall) = (pitch + 2 * LEAD, bh + 2 * LEAD);
            let mut data = vec![OUTSIDE; tall * wide];
            for v in 0..tall {
                let sy = (by0 + v).wrapping_sub(PAD + LEAD);
                if !(ry..ry + rh).contains(&sy) {
                    continue;
                }
                for u in 0..wide {
                    let sx = (x0 + u).wrapping_sub(PAD + LEAD);
                    if (rx..rx + rw).contains(&sx) {
                        data[v * wide + u] = frame.signed_at(sx, sy);
                    }
                }
            }
            let dims = (x0.wrapping_sub(LEAD), by0.wrapping_sub(LEAD), wide, tall);
            let pv = fill_orientation(frame, &data, gains, dims);
            if is_cancelled(cancel) {
                return None;
            }
            let green = green::fill_green(frame, &data, &pv, gains, noise, dims);
            drop(pv);
            if is_cancelled(cancel) {
                return None;
            }
            // The orientation margin is no longer needed. Compact toward
            // the start so the two large planes need no replacement buffers.
            let [data, green] = [data, green].map(|mut plane| {
                for row in 0..bh {
                    let start = (row + LEAD) * wide + LEAD;
                    plane.copy_within(start..start + pitch, row * pitch);
                }
                plane.truncate(bh * pitch);
                plane
            });
            let dims = (x0, by0, pitch, bh);
            let [fc_r, fc_b] = fill_color_diffs(frame, &data, &green, gains, dims);
            if is_cancelled(cancel) {
                return None;
            }
            let band_chroma = chroma::BandChroma::build(&green, [&fc_r, &fc_b], (pitch, bh));

            // Finish the pixels around this band too. The last two filters need them.
            const EDGE: usize = PAD - MARGIN;
            let full = w + 2 * MARGIN;
            let mut finished = vec![sample::Pixel::default(); full * (bh - 2 * EDGE)];

            let mut checks = chroma::RowChecks::default();
            for (v, row) in finished.chunks_mut(full).enumerate() {
                if is_cancelled(cancel) {
                    return None;
                }
                let row_start = (v + EDGE) * pitch + EDGE;
                checks.fill(
                    &data,
                    &green,
                    [&fc_r, &fc_b],
                    &band_chroma,
                    (row_start, full, pitch),
                );
                let sy = (by0 + v).wrapping_sub(MARGIN);
                for (u, pixel) in row.iter_mut().enumerate() {
                    let i = row_start + u;
                    let c0 = data[i];
                    if c0 == OUTSIDE {
                        continue;
                    }
                    let sx = (x0 + u).wrapping_sub(MARGIN);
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
                    let g = green[i].max(fl[1]);
                    let color = match own {
                        1 => [
                            ((c0 + dr) / gains[0]).max(fl[0]),
                            c0,
                            ((c0 + db) / gains[2]).max(fl[2]),
                        ],
                        0 => [c0, g, ((g + db) / gains[2]).max(fl[2])],
                        _ => [((g + dr) / gains[0]).max(fl[0]), g, c0],
                    };
                    let (gap, spread) = if own == 1 {
                        (0., 0.)
                    } else {
                        let level = expected.variance(c0.max(0.)) * gains[own].powi(2);
                        (
                            gains[own] * c0 - [dr, 0., db][own] - green[i],
                            (level + 0.5 * expected.variance(g.max(0.))) / DEMOSAIC_NOISE,
                        )
                    };
                    *pixel = sample::Pixel {
                        color,
                        floor: fl,
                        gap,
                        noise: spread,
                        own,
                    };
                }
            }
            drop((data, green, fc_r, fc_b, band_chroma));
            if is_cancelled(cancel) {
                return None;
            }
            sample::restore(&mut finished, full, gains);

            if is_cancelled(cancel) {
                return None;
            }
            // The render area within `finished`. It may end inside this band.
            let skip = sample::REACH;
            let inside = |origin: usize, len: usize, start: usize, size: usize| {
                let lo = (start + MARGIN).saturating_sub(origin + skip);
                let hi = start + len + MARGIN - origin - skip;
                (lo.min(size - 1), hi.min(size))
            };
            let (left, right) = inside(x0, rw, rx, full - 2 * skip);
            let (top, bottom) = inside(by0, rh, ry, bh - 2 * (EDGE + skip));
            let luma = |u: usize, v: usize| {
                let [r, g, b] = finished[(v + skip) * full + u + skip].color;
                0.25 * (gains[0] * r + 2. * g + gains[2] * b)
            };
            let size = (w, rows.len() / w);
            let found = carrier::pattern(luma, (left, right, top, bottom), size);
            let share = (gains[0] * gains[0] + 2. + gains[2] * gains[2]) / 4.;
            let at = |u: usize, v: usize| finished[(v + MARGIN) * full + MARGIN + u];
            let pattern = carrier::weigh(&found, size, |u, v| {
                share * expected.variance(at(u, v).color[1].max(0.)) / DEMOSAIC_NOISE
            });
            for (i, (pixel, shift)) in rows.iter_mut().zip(pattern).enumerate() {
                let sample::Pixel { color, floor, .. } = at(i % w, i / w);
                *pixel = std::array::from_fn(|c| {
                    (color[c] - shift / gains[c]).max(color[c].min(floor[c]))
                });
            }
            Some(())
        })
}
