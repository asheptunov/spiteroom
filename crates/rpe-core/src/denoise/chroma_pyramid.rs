//! Quarter-resolution joint `(Y, Cr, Cb)` à-trous pyramid and joint bilateral
//! upsampling for V2 Color NR (#630). Stops chroma smoothing across isoluminant
//! vivid-to-neutral boundaries as well as luminance edges, while preserving
//! flat-background chroma denoising and 1:1 crop == full-export identity.
use super::{
    cells::{straddle_at, Cells},
    chroma::{chroma_variance, Tuning},
    is_cancelled,
    xtrans::guide_axis,
    AtomicBool, Calibration, DenoiseApply, DenoisePlanes,
};
use crate::render::smoothstep;
use rayon::prelude::*;

#[path = "defringe.rs"]
pub(super) mod defringe;

/// Compute the sequence of `(step, blend_fraction)` à-trous levels matching the
/// spatial variance of two cascaded radius-`r` box filters (`(2/3) * r * (r + 1)`).
fn levels(radius: f32) -> Vec<(usize, f32)> {
    let target = (2.0 / 3.0) * radius * (radius + 1.0);
    let mut out = Vec::new();
    let mut done = 0.0f32;
    let mut step = 1usize;
    while done < target && step <= 32 {
        let level_var = 0.5 * (step * step) as f32;
        let frac = ((target - done) / level_var).clamp(0.0, 1.0);
        if frac > 1e-6 {
            out.push((step, frac));
        }
        done += level_var;
        step *= 2;
    }
    out
}

#[inline]
fn straddle_1d(a: f32, m: f32, b: f32) -> f32 {
    let d1 = a - m;
    let d2 = m - b;
    if d1 * d2 > 0.0 {
        d1.abs().min(d2.abs())
    } else {
        0.0
    }
}

/// How far cell `(i, j)` sits between opposing neighbors, squared, as
/// `[luminance, chroma]`. See [`cell_purity`].
#[inline]
pub(super) fn straddle(p: &DenoisePlanes, i: usize, j: usize) -> [f32; 2] {
    let w = p.qw;
    let h = p.qh;
    let k = j * w + i;
    let l = p.y[k];
    let r = p.raw_cr[k];
    let b = p.raw_cb[k];
    let mut s_y = 0.0f32;
    let mut s_c = 0.0f32;
    let mut check = |ka: usize, kb: usize| {
        s_y = s_y.max(straddle_1d(p.y[ka], l, p.y[kb]).powi(2));
        s_c = s_c.max(
            straddle_1d(p.raw_cr[ka], r, p.raw_cr[kb]).powi(2)
                + straddle_1d(p.raw_cb[ka], b, p.raw_cb[kb]).powi(2),
        );
    };
    let hx = i > 0 && i + 1 < w;
    let hy = j > 0 && j + 1 < h;
    if hx {
        check(k - 1, k + 1);
    }
    if hy {
        check(k - w, k + w);
    }
    if hx && hy {
        check(k - w - 1, k + w + 1);
        check(k - w + 1, k + w - 1);
    }
    [s_y, s_c]
}

/// Purity in `[0.0, 1.0]` of quarter-res cell `(i, j)`. A `4×4` cell that
/// straddles a sharp luminance or chroma edge sits strictly between opposing
/// neighbors along an axis or diagonal, so its block mean mixes both sides
/// and gets suppressed (#647). Pure interior cells and 1-cell thin features
/// have `straddle == 0` and return `1.0`.
#[inline]
pub(super) fn cell_purity(p: &DenoisePlanes, i: usize, j: usize, y_inv: f32, c_inv: f32) -> f32 {
    purity(straddle(p, i, j), y_inv, c_inv)
}

#[inline]
pub(super) fn purity([s_y, s_c]: [f32; 2], y_inv: f32, c_inv: f32) -> f32 {
    let wy = 1.0 - smoothstep(0.35, 2.25, s_y * y_inv);
    let wc = 1.0 - smoothstep(0.35, 2.25, s_c * c_inv);
    wy * wc
}

/// Filter quarter-res `raw_cr, raw_cb` with a joint `(Y, Cr, Cb)` à-trous
/// pyramid over `0..rows`, adding exact padding rows below `rows` so cropped
/// 1:1 renders match full-frame exports bit-for-bit.
pub(super) fn filter(
    p: &DenoisePlanes,
    radius: f32,
    sensitivity: f32,
    detail_scale: f32,
    rows: usize,
    cancel: Option<&AtomicBool>,
) -> Option<[Vec<f32>; 2]> {
    let plan = levels(radius);
    let halo: usize = plan.iter().map(|&(s, _)| s).sum();
    let h = rows.saturating_add(halo).min(p.qh);
    let w = p.qw;
    let n = w * h;
    let mut cr = p.raw_cr[..n].to_vec();
    let mut cb = p.raw_cb[..n].to_vec();
    let mut next_cr = vec![0.0f32; n];
    let mut next_cb = vec![0.0f32; n];
    let y_plane = &p.y[..n];
    let purity: Vec<f32> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            (0..w).map(move |x| {
                let lp = p.y[y * w + x].max(0.0);
                let var = chroma_variance(sensitivity, lp);
                let y_inv = ((0.10 * lp + 0.004).powi(2) + 0.5 * var).recip();
                let c_floor = 0.022 + 0.085 * lp;
                let c_inv = ((c_floor * c_floor + 24.0 * var) * detail_scale)
                    .max(1e-12)
                    .recip();
                cell_purity(p, x, y, y_inv, c_inv)
            })
        })
        .collect();

    for &(step, frac) in &plan {
        if is_cancelled(cancel) {
            return None;
        }
        let step_f = step as f32;
        // High-ISO chroma mottle is spatially correlated across 4–20 px, so
        // decay variance more gently across coarse scales while keeping
        // luminance and purity guards tight against macro-edge bleed (#658).
        let noise_decay = step_f.powf(-0.55);
        let floor_decay = step_f.powf(-0.20);

        next_cr
            .par_chunks_mut(w)
            .zip(next_cb.par_chunks_mut(w))
            .enumerate()
            .try_for_each(|(y, (out_r, out_b))| {
                if is_cancelled(cancel) {
                    return None;
                }
                let y0 = y.saturating_sub(step);
                let y2 = (y + step).min(h - 1);
                let row_ids = [y0 * w, y * w, y2 * w];
                for x in 0..w {
                    let k = row_ids[1] + x;
                    let l = y_plane[k];
                    let lp = l.max(0.0);
                    let c0 = cr[k];
                    let b0 = cb[k];
                    let var = chroma_variance(sensitivity, lp);
                    let var_lvl = var * noise_decay;
                    let y_scale = ((0.12 * lp + 0.004).powi(2) + 0.5 * var_lvl).recip();
                    let c_floor = (0.022 + 0.085 * lp) * floor_decay;
                    let c_scale = ((c_floor * c_floor + 24.0 * var_lvl) * detail_scale)
                        .max(1e-12)
                        .recip();

                    let x0 = x.saturating_sub(step);
                    let x2 = (x + step).min(w - 1);
                    let col_ids = [x0, x, x2];
                    let mut dr_sum = 0.0f32;
                    let mut db_sum = 0.0f32;
                    for (j, &ry) in row_ids.iter().enumerate() {
                        for (i, &cx) in col_ids.iter().enumerate() {
                            if (i, j) == (1, 1) {
                                continue;
                            }
                            let idx = ry + cx;
                            let dy = y_plane[idx] - l;
                            let dr = cr[idx] - c0;
                            let db = cb[idx] - b0;
                            let spatial = if i == 1 || j == 1 { 0.125 } else { 0.0625 };
                            let wy = 1.0 - smoothstep(1.0, 4.0, y_scale * dy * dy);
                            let wc = 1.0 - smoothstep(1.0, 4.0, c_scale * (dr * dr + db * db));
                            let wt = spatial * (0.20 + 0.80 * purity[idx]) * wy * wc;
                            dr_sum += wt * dr;
                            db_sum += wt * db;
                        }
                    }
                    out_r[x] = c0 + frac * dr_sum;
                    out_b[x] = b0 + frac * db_sum;
                }
                Some(())
            })?;
        std::mem::swap(&mut cr, &mut next_cr);
        std::mem::swap(&mut cb, &mut next_cb);
    }

    cr.truncate(rows * w);
    cb.truncate(rows * w);
    Some([cr, cb])
}

/// Build and attach the cached (at default smoothness) or row-trimmed chroma
/// pyramid target onto `pass`, with what its pixels need to know per cell.
pub(super) fn attach(
    pass: &mut DenoiseApply<'_>,
    iso: Option<u32>,
    tuning: &Tuning,
    calib: &Calibration,
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let scale = (pass.color_amount / 25.).max(1.);
    // Preserve true linear noise scaling above ISO 6400 inside the pyramid
    // without shifting legacy EdgeGuard thresholds (#658).
    let sensitivity = (iso.unwrap_or(400) as f32 / 100.).clamp(1., 256.);
    // Gently extend coarse smoothing reach above ISO 3200 so default Color 25
    // clears medium-scale high-ISO blotches while keeping Color 100 strictly stronger.
    let iso_boost = (1.0 + 0.30 * (sensitivity / 32.0).max(1.0).log2()).min(1.65);
    let base_radius = calib.chroma_nr_radius * iso_boost;
    let primary_radius = tuning.filter.reach(base_radius, scale);
    let retain_primary =
        pass.retain_stronger && (tuning.smoothness == 0. || pass.stronger.is_none());
    let primary = if tuning.smoothness == 0. || retain_primary {
        let primary_scope = super::stronger::Scope {
            retain: retain_primary,
            rows: pass.target_rows,
        };
        Some(super::stronger::cached_pyramid(
            pass.planes,
            primary_radius,
            sensitivity,
            tuning.variance,
            primary_scope,
            cancel,
        )?)
    } else {
        None
    };
    pass.stronger = Some(if tuning.smoothness == 0. {
        primary.unwrap()
    } else {
        let radius = tuning
            .filter
            .reach(base_radius * tuning.smoothness.exp2(), scale);
        std::sync::Arc::new(filter(
            pass.planes,
            radius,
            sensitivity,
            tuning.variance,
            pass.target_rows,
            cancel,
        )?)
    });
    let cells = Cells::build(pass.planes, pass.color_planes(), cancel)?;
    if let Some(guard) = pass.edge_guard.as_mut() {
        guard.cells = Some(cells);
    }
    Some(())
}

/// Joint `(Y, Cr, Cb)` 2×2 bilateral upsampling from quarter-res targets to
/// a native pixel. Matches plain bilinear on flat regions and stops 1–3 px
/// bilinear chroma bleeding across sharp isoluminant or luminance borders.
#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn sample_bilateral(
    p: &DenoisePlanes,
    cells: Option<&Cells>,
    planes: [&[f32]; 2],
    x: usize,
    y: usize,
    [l, cr, cb]: [f32; 3],
    var: f32,
    fallback: [f32; 2],
) -> [f32; 2] {
    let rx = x - p.x0;
    let ry = y - p.y0;
    let (i0, i1, _) = guide_axis(rx, p.qw);
    let (j0, j1, _) = guide_axis(ry, p.qh);
    let idx = [
        j0 * p.qw + i0,
        j0 * p.qw + i1,
        j1 * p.qw + i0,
        j1 * p.qw + i1,
    ];
    let lp = l.max(0.0);
    let y_lim = (0.10 * lp + 0.004).powi(2) + 0.5 * var;
    let c_lim = (0.018 + 0.075 * lp).powi(2) + 24.0 * var;
    let (r0, b0) = (planes[0][idx[0]], planes[1][idx[0]]);
    let y0 = p.y[idx[0]];
    let mut span_y = 0.0f32;
    let mut span_c = 0.0f32;
    for &k in &idx[1..] {
        span_y = span_y.max((p.y[k] - y0).powi(2));
        span_c = span_c.max((planes[0][k] - r0).powi(2) + (planes[1][k] - b0).powi(2));
    }
    let y_inv = y_lim.recip();
    let c_inv = c_lim.recip();
    let edge_t = smoothstep(0.25, 1.0, (span_y * y_inv).max(span_c * c_inv));
    if edge_t <= 0.0 {
        return fallback;
    }
    // Search a 3×3 quarter-res neighborhood and reject edge-straddling cells
    // whose 4×4 mean mixes both sides (#647). Pure-side cells 1 step away then
    // supply clean denoised chroma right up to the boundary.
    let u = (rx as f32 - 1.5) / super::SCALE as f32;
    let v = (ry as f32 - 1.5) / super::SCALE as f32;
    let ix = (rx / super::SCALE).min(p.qw - 1);
    let iy = (ry / super::SCALE).min(p.qh - 1);
    let planes_h = (planes[0].len() / p.qw).min(p.qh);
    let mut sum_r = 0.0f32;
    let mut sum_b = 0.0f32;
    let mut w_sum = 0.0f32;
    for j in iy.saturating_sub(1)..=(iy + 1).min(planes_h - 1) {
        let dv2 = (j as f32 - v).powi(2);
        let row = j * p.qw;
        for i in ix.saturating_sub(1)..=(ix + 1).min(p.qw - 1) {
            let k = row + i;
            let wp = 0.08 + 0.92 * purity(straddle_at(cells, p, i, j), y_inv, c_inv);
            let ws = (1.0 + 1.5 * ((i as f32 - u).powi(2) + dv2)).recip();
            let dy_n = (p.y[k] - l).powi(2) * y_inv;
            let pr = planes[0][k];
            let pb = planes[1][k];
            let dc_n = ((pr - cr).powi(2) + (pb - cb).powi(2)) * c_inv;
            let wy = (1.0 + dy_n * dy_n).recip();
            let wc = (1.0 + dc_n * dc_n).recip();
            let w = ws * wp * wy * wc;
            sum_r += w * pr;
            sum_b += w * pb;
            w_sum += w;
        }
    }
    if w_sum > 1e-12 {
        let [tr, tb] = [sum_r / w_sum, sum_b / w_sum];
        [
            fallback[0] + edge_t * (tr - fallback[0]),
            fallback[1] + edge_t * (tb - fallback[1]),
        ]
    } else {
        fallback
    }
}

#[inline]
pub(super) fn apply_guard(
    p: &DenoisePlanes,
    guard: &super::chroma::EdgeGuard,
    xy: (usize, usize),
    raw_c: [f32; 3],
    planes: [&[f32]; 2],
    bilinear: [f32; 2],
) -> [f32; 2] {
    let base_t = if guard.smooth_halo_guard {
        sample_bilateral(
            p,
            guard.cells.as_ref(),
            planes,
            xy.0,
            xy.1,
            raw_c,
            guard.variance(raw_c[0]),
            bilinear,
        )
    } else {
        bilinear
    };
    let aligned = guard.align_target(p, xy, raw_c[0], planes, base_t);
    let refined = guard.refine(p, (xy.0 - p.x0, xy.1 - p.y0), raw_c, aligned);
    if guard.smooth_halo_guard {
        let ix = ((xy.0 - p.x0) / super::SCALE).min(p.qw - 1);
        let iy = ((xy.1 - p.y0) / super::SCALE).min(p.qh - 1);
        match &guard.cells {
            Some(cells) => cells
                .fringe(iy * p.qw + ix)
                .map_or(refined, |f| f.clamp(raw_c[0], refined)),
            None => {
                defringe::cell(p, planes, ix, iy).map_or(refined, |f| f.clamp(raw_c[0], refined))
            }
        }
    } else {
        refined
    }
}
