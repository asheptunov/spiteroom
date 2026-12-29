//! Capped moiré smoothing inside the V2.0 Color pyramid (#668).
use crate::denoise::{
    chroma::chroma_variance,
    moire::{amplitude, K_NYQ},
    DenoisePlanes,
};

/// Strict upper bound on cumulative moiré-driven chroma shift: `<= K_CAP * A_nyq`.
/// Aliased chroma is bounded by the luma oscillation that caused it; capping
/// the extra shift keeps vivid edges with little Nyquist energy untouched.
pub(super) const K_CAP: f32 = 9.0;

/// Apply one pyramid level's moiré-only delta while capping the cumulative
/// moiré shift `[mr, mb]` to radius `<= K_CAP * nyq`. Returns the incremental
/// capped step `[step_mr, step_mb]` and updates `[mr, mb]` in place.
#[inline]
pub(super) fn step_capped(acc: &mut [f32; 2], extra: [f32; 2], nyq: f32) -> [f32; 2] {
    let cap = K_CAP * nyq;
    if cap <= 0.0 || (extra[0] == 0.0 && extra[1] == 0.0) {
        return [0.0, 0.0];
    }
    let mut nr = acc[0] + extra[0];
    let mut nb = acc[1] + extra[1];
    let norm2 = nr * nr + nb * nb;
    if norm2 > cap * cap {
        let s = cap / norm2.sqrt();
        nr *= s;
        nb *= s;
    }
    let step = [nr - acc[0], nb - acc[1]];
    *acc = [nr, nb];
    step
}

/// Evaluate one quarter-res cell in an à-trous chroma pyramid level, combining
/// standard noise-scaled smoothing with Nyquist variance inflation capped to
/// `K_CAP * A_nyq` (#668).
#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn pyramid_pixel(
    p: &DenoisePlanes,
    cr: &[f32],
    cb: &[f32],
    purity: &[f32],
    row_ids: [usize; 3],
    (x, w, step): (usize, usize, usize),
    (sensitivity, detail_scale, noise_decay, floor_decay, frac): (f32, f32, f32, f32, f32),
    moire_acc: Option<&mut [f32; 2]>,
) -> [f32; 2] {
    let k = row_ids[1] + x;
    let l = p.y[k];
    let lp = l.max(0.0);
    let (c0, b0) = (cr[k], cb[k]);
    let var_lvl = chroma_variance(sensitivity, lp) * noise_decay;
    let nyq = amplitude(p, k);
    let nyq_var = (K_NYQ * nyq) * (K_NYQ * nyq);
    let y_scale = ((0.12 * lp + 0.004).powi(2) + 0.5 * var_lvl).recip();
    let c_floor = (0.022 + 0.085 * lp) * floor_decay;
    let c_base = ((c_floor * c_floor + 24.0 * var_lvl) * detail_scale)
        .max(1e-12)
        .recip();
    let c_eff = if nyq_var > 0.0 {
        ((c_floor * c_floor + 24.0 * (var_lvl + nyq_var)) * detail_scale)
            .max(1e-12)
            .recip()
    } else {
        c_base
    };
    let col_ids = [x.saturating_sub(step), x, (x + step).min(w - 1)];
    let (mut dr_sum, mut db_sum, mut er_sum, mut eb_sum) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (j, &ry) in row_ids.iter().enumerate() {
        for (i, &cx) in col_ids.iter().enumerate() {
            if (i, j) == (1, 1) {
                continue;
            }
            let idx = ry + cx;
            let dy = p.y[idx] - l;
            let dr = cr[idx] - c0;
            let db = cb[idx] - b0;
            let spatial = if i == 1 || j == 1 { 0.125 } else { 0.0625 };
            let wy = 1.0 - crate::render::smoothstep(1.0, 4.0, y_scale * dy * dy);
            let dc2 = dr * dr + db * db;
            let wc_b = 1.0 - crate::render::smoothstep(1.0, 4.0, c_base * dc2);
            let common = spatial * (0.20 + 0.80 * purity[idx]) * wy;
            let wb = common * wc_b;
            dr_sum += wb * dr;
            db_sum += wb * db;
            if nyq_var > 0.0 {
                let wc_e = 1.0 - crate::render::smoothstep(1.0, 4.0, c_eff * dc2);
                let we = common * (wc_e - wc_b).max(0.0);
                er_sum += we * dr;
                eb_sum += we * db;
            }
        }
    }
    let mut out = [c0 + frac * dr_sum, b0 + frac * db_sum];
    if let Some(acc) = moire_acc {
        let [smr, smb] = step_capped(acc, [frac * er_sum, frac * eb_sum], nyq);
        out[0] += smr;
        out[1] += smb;
    }
    out
}
