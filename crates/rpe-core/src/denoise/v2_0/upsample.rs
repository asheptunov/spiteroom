//! Bilateral upsampling from the color pyramid to native pixels.
use super::{
    cells::{straddle_at, Cells},
    chroma_pyramid::{defringe, purity},
    DenoisePlanes,
};
use crate::{
    denoise::{moire, xtrans::guide_axis},
    render::smoothstep,
};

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
    let nyq_var = moire::extra_variance_xy(p, rx, ry);
    let y_lim = (0.10 * lp + 0.004).powi(2) + 0.5 * var;
    let c_lim = (0.018 + 0.075 * lp).powi(2) + 24.0 * (var + nyq_var);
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
    guard: &super::chroma::EdgeGuardV2_0,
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
