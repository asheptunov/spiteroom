//! Quarter-resolution joint `(Y, Cr, Cb)` à-trous pyramid and joint bilateral
//! upsampling for V2 Color NR (#630). Stops chroma smoothing across isoluminant
//! vivid-to-neutral boundaries as well as luminance edges, while preserving
//! flat-background chroma denoising and 1:1 crop == full-export identity.
use super::{
    chroma::{chroma_sensitivity, chroma_variance, Tuning},
    is_cancelled,
    xtrans::guide_axis,
    AtomicBool, Calibration, DenoiseApply, DenoisePlanes,
};
use crate::render::smoothstep;
use rayon::prelude::*;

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

    for &(step, frac) in &plan {
        if is_cancelled(cancel) {
            return None;
        }
        let step_f = step as f32;
        let noise_decay = 1.0 / step_f;
        let floor_decay = step_f.powf(-0.35);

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
                    let y_scale = ((0.10 * lp + 0.004).powi(2) + 0.5 * var_lvl).recip();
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
                            let wt = spatial * wy * wc;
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
/// pyramid target onto `pass`.
pub(super) fn attach(
    pass: &mut DenoiseApply<'_>,
    iso: Option<u32>,
    tuning: &Tuning,
    calib: &Calibration,
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let scale = (pass.color_amount / 25.).max(1.);
    let primary_radius = tuning.filter.reach(calib.chroma_nr_radius, scale);
    let sensitivity = chroma_sensitivity(iso);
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
            .reach(calib.chroma_nr_radius * tuning.smoothness.exp2(), scale);
        std::sync::Arc::new(filter(
            pass.planes,
            radius,
            sensitivity,
            tuning.variance,
            pass.target_rows,
            cancel,
        )?)
    });
    Some(())
}

/// Joint `(Y, Cr, Cb)` 2×2 bilateral upsampling from quarter-res targets to
/// a native pixel. Matches plain bilinear on flat regions and stops 1–3 px
/// bilinear chroma bleeding across sharp isoluminant or luminance borders.
#[inline]
pub(super) fn sample_bilateral(
    p: &DenoisePlanes,
    planes: [&[f32]; 2],
    x: usize,
    y: usize,
    [l, cr, cb]: [f32; 3],
    var: f32,
    fallback: [f32; 2],
) -> [f32; 2] {
    let (i0, i1, fu) = guide_axis(x - p.x0, p.qw);
    let (j0, j1, fv) = guide_axis(y - p.y0, p.qh);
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
    if span_y <= 0.25 * y_lim && span_c <= 0.25 * c_lim {
        return fallback;
    }
    let bw = [
        (1.0 - fu) * (1.0 - fv),
        fu * (1.0 - fv),
        (1.0 - fu) * fv,
        fu * fv,
    ];
    let y_inv = y_lim.recip();
    let c_inv = c_lim.recip();
    let mut sum_r = 0.0f32;
    let mut sum_b = 0.0f32;
    let mut w_sum = 0.0f32;
    for (k, w0) in idx.into_iter().zip(bw) {
        let dy2 = (p.y[k] - l).powi(2);
        let dc2 = (planes[0][k] - cr).powi(2) + (planes[1][k] - cb).powi(2);
        let wy = 1.0 - smoothstep(0.5, 2.5, dy2 * y_inv);
        let wc = 1.0 - smoothstep(0.5, 2.5, dc2 * c_inv);
        let w = w0 * wy * wc;
        sum_r += w * planes[0][k];
        sum_b += w * planes[1][k];
        w_sum += w;
    }
    if w_sum > 1e-4 {
        [sum_r / w_sum, sum_b / w_sum]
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
    guard.refine(p, (xy.0 - p.x0, xy.1 - p.y0), raw_c, aligned)
}
