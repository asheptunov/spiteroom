//! False-color median and radial Nyquist beat-moiré suppression for V2 Bayer
//! edge demosaic (#660).
use super::super::OUTSIDE;

#[inline]
fn median9(mut v: [f32; 9]) -> f32 {
    v.sort_unstable_by(f32::total_cmp);
    v[4]
}

/// 3x3 median filter on raw color-difference planes `(cd_r, cd_b)` across
/// `6..bh-6` to suppress 1px Bayer phase zippers.
pub(super) fn filter_color_diffs(
    data: &[f32],
    cd_r: &[f32],
    cd_b: &[f32],
    (pitch, bh): (usize, usize),
) -> [Vec<f32>; 2] {
    let mut fc_r = cd_r.to_vec();
    let mut fc_b = cd_b.to_vec();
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
            fc_r[i] = median9(s9(cd_r));
            fc_b[i] = median9(s9(cd_b));
        }
    }
    [fc_r, fc_b]
}

/// Refine `(dr, db)` at interior pixel `i`: suppress periodic Nyquist moiré
/// across H, V, and diagonals, blending stride-2 with stride-6 averages to
/// cancel wider radial beat waves on fine repeating textures (#660).
#[inline]
pub(super) fn refine_pixel(
    data: &[f32],
    green: &[f32],
    fc_r: &[f32],
    fc_b: &[f32],
    i: usize,
    pitch: usize,
) -> (f32, f32) {
    let p = pitch as isize;
    let (mut dr, mut db) = (fc_r[i], fc_b[i]);
    let valid_r = |rad: isize| {
        data[i.wrapping_add_signed(-rad * p - rad)] != OUTSIDE
            && data[i.wrapping_add_signed(-rad * p + rad)] != OUTSIDE
            && data[i.wrapping_add_signed(rad * p - rad)] != OUTSIDE
            && data[i.wrapping_add_signed(rad * p + rad)] != OUTSIDE
    };
    if valid_r(2) {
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
        let no_macro = 1. - super::super::smoothstep(0.20, 0.45, step_c);
        let nyq = alt(1)
            .max(alt(pitch))
            .max(0.85 * alt(pitch + 1).max(alt(pitch - 1)));
        let w = super::super::smoothstep(0.03 * g_ref, 0.14 * g_ref, nyq) * no_macro;
        if w > 0. {
            let avg9 = |buf: &[f32], s: isize| -> f32 {
                [-s, 0, s]
                    .into_iter()
                    .map(|dy| {
                        let r = i.wrapping_add_signed(dy * p);
                        buf[r.wrapping_add_signed(-s)] + buf[r] + buf[r.wrapping_add_signed(s)]
                    })
                    .sum::<f32>()
                    * (1. / 9.)
            };
            let (ar2, ab2) = (avg9(fc_r, 2), avg9(fc_b, 2));
            let (ar, ab) = if valid_r(6) {
                // Only widen to stride-6 (13px) when there is no macro color or
                // luminance boundary within ±6 px so bright edges never leak into
                // adjacent dark skies (#660).
                let mut macro_c6 = step_c;
                let mut macro_g6 = 0.0f32;
                for dy in [-6isize, 0, 6] {
                    let r = i.wrapping_add_signed(dy * p);
                    for dx in [-6isize, 0, 6] {
                        let j = r.wrapping_add_signed(dx);
                        macro_c6 = macro_c6
                            .max((fc_r[j] - fc_r[i]).abs())
                            .max((fc_b[j] - fc_b[i]).abs());
                        macro_g6 = macro_g6.max((green[j] - green[i]).abs());
                    }
                }
                let safe6 = (1. - super::super::smoothstep(0.12, 0.30, macro_c6))
                    * (1. - super::super::smoothstep(0.35 * g_ref, 0.90 * g_ref, macro_g6));
                let beat_w =
                    super::super::smoothstep(0.05 * g_ref, 0.16 * g_ref, nyq) * no_macro * safe6;
                if beat_w > 0. {
                    let (ar6, ab6) = (avg9(fc_r, 6), avg9(fc_b, 6));
                    (
                        ar2 + 0.80 * beat_w * (ar6 - ar2),
                        ab2 + 0.80 * beat_w * (ab6 - ab2),
                    )
                } else {
                    (ar2, ab2)
                }
            } else {
                (ar2, ab2)
            };
            dr += w * (ar - dr);
            db += w * (ab - db);
        }
    }
    (dr, db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stride6_nyquist_suppresses_diagonal_beat_wave_and_stops_at_macro_edge() {
        let pitch = 32usize;
        let bh = 32usize;
        let n = pitch * bh;
        let data = vec![0.3f32; n];
        // Diagonal 2px Nyquist oscillation in green + 12px false-color beat wave in fc_r.
        let mut green = vec![0.3f32; n];
        let mut fc_r = vec![0.0f32; n];
        let fc_b = vec![0.0f32; n];
        for y in 0..bh {
            for x in 0..pitch {
                let k = y * pitch + x;
                green[k] = if (x + y) % 2 == 0 { 0.36 } else { 0.24 };
                fc_r[k] = 0.04 * ((x as f32) * std::f32::consts::TAU / 12.0).cos();
            }
        }
        let center = 16 * pitch + 16;
        let (dr, _) = refine_pixel(&data, &green, &fc_r, &fc_b, center, pitch);
        assert!(
            dr.abs() < fc_r[center].abs() * 0.45,
            "stride-6 beat filter should damp 12px Nyquist wave: {dr} vs {}",
            fc_r[center]
        );
        // Place a bright colored macro edge 6 px to the right: safe6 must block stride-6 leak.
        let mut edge_g = green.clone();
        let mut edge_r = vec![0.0f32; n];
        for y in 0..bh {
            for x in 22..pitch {
                edge_g[y * pitch + x] = 0.85;
                edge_r[y * pitch + x] = 0.40;
            }
        }
        let (dr_edge, _) = refine_pixel(&data, &edge_g, &edge_r, &fc_b, center, pitch);
        assert!(
            dr_edge.abs() < 1e-5,
            "safe6 must prevent stride-6 macro edge leak, got {dr_edge}"
        );
    }
}
