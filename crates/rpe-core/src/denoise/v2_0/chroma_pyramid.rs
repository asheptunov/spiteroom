//! Quarter-resolution joint `(Y, Cr, Cb)` à-trous pyramid and joint bilateral
//! upsampling for V2 Color NR (#630). Stops chroma smoothing across isoluminant
//! vivid-to-neutral boundaries as well as luminance edges, while preserving
//! flat-background chroma denoising and 1:1 crop == full-export identity.
use super::{
    cells::Cells, chroma::Tuning, is_cancelled, AtomicBool, Calibration, DenoiseApplyV2_0,
    DenoisePlanes,
};
use crate::{
    denoise::{
        chroma::chroma_variance,
        moire,
        stronger::{Key, Pair, Scope, Targets},
    },
    render::smoothstep,
};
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
) -> Option<Targets> {
    let plan = levels(radius);
    let halo: usize = plan.iter().map(|&(s, _)| s).sum();
    let h = rows.saturating_add(halo).min(p.qh);
    let w = p.qw;
    let n = w * h;
    let mut cr = p.raw_cr[..n].to_vec();
    let mut cb = p.raw_cb[..n].to_vec();
    let mut next_cr = vec![0.0f32; n];
    let mut next_cb = vec![0.0f32; n];
    let has_nyq = !p.nyquist.is_empty();
    let mut moire_acc = if has_nyq {
        vec![[0.0f32; 2]; n]
    } else {
        Vec::new()
    };
    let purity: Vec<f32> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            (0..w).map(move |x| {
                let k = y * w + x;
                let lp = p.y[k].max(0.0);
                let var = chroma_variance(sensitivity, lp);
                let y_inv = ((0.10 * lp + 0.004).powi(2) + 0.5 * var).recip();
                let c_floor = 0.022 + 0.085 * lp;
                let c_var = var + moire::extra_variance(p, k);
                let c_inv = ((c_floor * c_floor + 24.0 * c_var) * detail_scale)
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
        let params = (
            sensitivity,
            detail_scale,
            step_f.powf(-0.55),
            step_f.powf(-0.20),
            frac,
        );
        let run_row = |y: usize,
                       out_r: &mut [f32],
                       out_b: &mut [f32],
                       mut m_row: Option<&mut [[f32; 2]]>|
         -> Option<()> {
            if is_cancelled(cancel) {
                return None;
            }
            let row_ids = [y.saturating_sub(step) * w, y * w, (y + step).min(h - 1) * w];
            for x in 0..w {
                let acc = m_row.as_deref_mut().map(|r| &mut r[x]);
                let [r, b] = super::moire::pyramid_pixel(
                    p,
                    &cr,
                    &cb,
                    &purity,
                    row_ids,
                    (x, w, step),
                    params,
                    acc,
                );
                out_r[x] = r;
                out_b[x] = b;
            }
            Some(())
        };
        if has_nyq {
            next_cr
                .par_chunks_mut(w)
                .zip(next_cb.par_chunks_mut(w))
                .zip(moire_acc.par_chunks_mut(w))
                .enumerate()
                .try_for_each(|(y, ((out_r, out_b), m_row))| {
                    run_row(y, out_r, out_b, Some(m_row))
                })?;
        } else {
            next_cr
                .par_chunks_mut(w)
                .zip(next_cb.par_chunks_mut(w))
                .enumerate()
                .try_for_each(|(y, (out_r, out_b))| run_row(y, out_r, out_b, None))?;
        }
        std::mem::swap(&mut cr, &mut next_cr);
        std::mem::swap(&mut cb, &mut next_cb);
    }

    cr.truncate(rows * w);
    cb.truncate(rows * w);
    Some(Targets::pair([cr, cb]))
}

fn cached(
    p: &DenoisePlanes,
    radius: f32,
    sensitivity: f32,
    detail_scale: f32,
    scope: Scope,
    cancel: Option<&AtomicBool>,
) -> Option<Pair> {
    let key = Key::Pyramid {
        radius,
        sensitivity,
        detail_scale,
    };
    let (rows, retain) = p.retention(scope);
    p.stronger.get_or_build(key, retain, cancel, || {
        filter(p, radius, sensitivity, detail_scale, rows, cancel)
    })
}

/// Build and attach the cached (at default smoothness) or row-trimmed chroma
/// pyramid target onto `pass`, with what its pixels need to know per cell.
pub(super) fn attach(
    pass: &mut DenoiseApplyV2_0<'_>,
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
        let primary_scope = Scope {
            retain: retain_primary,
            rows: pass.target_rows,
        };
        Some(cached(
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
