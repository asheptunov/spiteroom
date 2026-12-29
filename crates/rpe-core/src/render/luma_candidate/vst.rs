//! Generalized square-root variance-stabilizing transform (VST) and noise-capped
//! 8×8 DCT AC shrinkage for V2 manual Luminance NR (#674).
//!
//! Running AC shrinkage in `f(y) = sqrt(y + c) - sqrt(c)` (with C^1 linear
//! extension for negative black-subtracted read noise) equalizes shot+read
//! noise variance across brightness and stops bright specular impulses or sharp
//! diagonal edges from ringing into deep shadows. Capping per-block MAD sigma
//! against the full-frame [`NoiseModel`] prevents high-contrast 8×8 blocks from
//! inflating sigma by 10–90× and wiping out real detail.

use super::{bayer, flat_weight, midband, project, wide_delta, Block, N};
use crate::denoise::NoiseModel;

/// Limit on a block's own noise reading, relative to the full-frame model.
/// Lightroom also smooths fine texture somewhat above the noise, most visibly
/// at low ISO (#715).
const CAP: f32 = 2.5;

#[inline]
fn to_vst(v: f32, c: f32, sc: f32, inv2sc: f32) -> f32 {
    if v >= 0.0 {
        (v + c).sqrt() - sc
    } else {
        v * inv2sc
    }
}

#[inline]
fn from_vst(u: f32, c: f32, sc: f32, two_sc: f32) -> f32 {
    if u >= 0.0 {
        let s = u + sc;
        s * s - c
    } else {
        u * two_sc
    }
}

/// Shrink 8×8 AC coefficients in generalized square-root VST space with a
/// full-frame `NoiseModel` upper cap on per-block MAD sigma, re-center the
/// linear-space residual to cancel quadratic inverse bias, and (above Luminance
/// 60) layer the existing linear-domain coarse/shadow/midband correction on top.
#[allow(clippy::too_many_arguments)]
pub(super) fn residual(
    input: &Block,
    forward: &Block,
    inverse: &Block,
    scales: &Block,
    knees: &Block,
    (flat_strength, bayer_strength): (f32, f32),
    nm: NoiseModel,
    area: midband::Neighborhood<'_>,
) -> Block {
    let c = nm.vst_c();
    let sc = c.sqrt();
    let two_sc = 2.0 * sc;
    let inv2sc = 1.0 / two_sc;
    let vst_in: Block = input.map(|row| row.map(|v| to_vst(v, c, sc, inv2sc)));
    let mut vf = project(forward, &project(forward, &vst_in));
    let mut vm: Block =
        std::array::from_fn(|j| std::array::from_fn(|i| vf[j][i].abs() * scales[j][i]));
    let vac = &mut vm.as_flattened_mut()[1..];
    let vmed = *vac.select_nth_unstable_by(31, f32::total_cmp).1;
    let v_mad = (1.4826 * vmed).max(1e-8);
    let v_cap = CAP * nm.vst_sigma();
    let v_sig = v_mad.min(v_cap).max(1e-8);

    vf[0][0] = 0.0;
    // Smooth rational shrinkage: the removed fraction is t^12 / (x^12 + t^12).
    // The turning point t sits well above the noise. At three times the noise
    // (#684) the strongest noise passed untouched and showed as stray dots once
    // sharpened, up to 1.6 times as strong as in Lightroom (#715).
    for ((coeff, weight), knee) in vf
        .as_flattened_mut()
        .iter_mut()
        .zip(scales.as_flattened())
        .zip(knees.as_flattened())
    {
        let x = coeff.abs() * weight / v_sig;
        let t = 1.6 * (knee - 0.50).max(0.5);
        let ratio = ((x / t) * (x / t)).powi(3);
        *coeff /= 1. + ratio * ratio;
    }

    let v_res = project(inverse, &project(inverse, &vf));
    // Averaging noise stays inside the block's own range. Only ringing around a
    // bright dot or edge leaves it, which would show as a dark halo.
    let values = vst_in.as_flattened();
    let low = values.iter().copied().fold(f32::INFINITY, f32::min);
    let high = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut d = [[0.0f32; N]; N];
    let mut sum_d = 0.0f32;
    for j in 0..N {
        for i in 0..N {
            let denoised_y = from_vst((vst_in[j][i] - v_res[j][i]).clamp(low, high), c, sc, two_sc);
            let diff = input[j][i] - denoised_y;
            d[j][i] = diff;
            sum_d += diff;
        }
    }
    // Bounded numerical mean re-centering cancels the quadratic inverse bias
    // (~ -Var(removed) in linear Y) on flat noisy blocks without spreading a
    // pedestal out of high-contrast edge blocks.
    let mean_d = sum_d * (1.0 / 64.0);
    let bias_lim = (2.0 * v_sig) * (2.0 * v_sig);
    let bias = mean_d.clamp(-bias_lim, bias_lim);
    for v in d.as_flattened_mut() {
        *v -= bias;
    }

    if flat_strength == 0. && bayer_strength == 0. {
        return d;
    }
    let freq = project(forward, &project(forward, input));
    let mut magnitudes: Block =
        std::array::from_fn(|j| std::array::from_fn(|i| freq[j][i].abs() * scales[j][i]));
    let ac = &mut magnitudes.as_flattened_mut()[1..];
    let mad_sigma = (1.4826 * *ac.select_nth_unstable_by(31, f32::total_cmp).1).max(1e-8);
    let original_dc = freq[0][0];
    let mean = original_dc * 0.125;
    let cap_sigma = mad_sigma.min(CAP * nm.sigma(mean)).max(1e-8);
    let bayer_dc = if bayer_strength > 0. {
        bayer_strength * bayer::correction(&area, &freq, cap_sigma)
    } else {
        0.
    };
    let (gain, dc, shadow, plane) = if flat_strength > 0. {
        let limit = 0.0005 + 0.009 * mean.clamp(0., 1.).sqrt();
        let gain = flat_strength * flat_weight(&freq, mad_sigma, limit);
        let (dc, shadow) = if gain > 0. {
            wide_delta(area.y, area.width, area.left, area.top, mean, limit)
        } else {
            (0., 0.)
        };
        (
            gain,
            8. * dc,
            shadow,
            area.fit(mean, limit, cap_sigma, flat_strength),
        )
    } else {
        (0., 0., 0., None)
    };
    let mut extra = [[0.0f32; N]; N];
    extra[0][0] = bayer_dc;
    let low = [(0, 1), (1, 0), (1, 1)].map(|(j, i)| (j, i, freq[j][i]));
    let removed_low = if gain > 0. || plane.is_some() {
        let rf = project(forward, &project(forward, &d));
        for (j, i, _) in low {
            extra[j][i] = rf[j][i];
        }
        Some(rf)
    } else {
        None
    };
    if gain > 0. {
        extra[0][0] = (0.8 + 0.2 * shadow) * gain * dc;
        for (j, i, inp) in low {
            let removed = &mut extra[j][i];
            *removed += (0.32 + 0.56 * shadow) * gain * (inp - *removed);
        }
    }
    if let Some(plane) = plane {
        plane.subtract(&mut extra, original_dc, low);
    }
    if let Some(rf) = removed_low {
        for (j, i, _) in low {
            extra[j][i] -= rf[j][i];
        }
    }
    let coarse = project(inverse, &project(inverse, &extra));
    for (dst, add) in d.as_flattened_mut().iter_mut().zip(coarse.as_flattened()) {
        *dst += *add;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::super::{correction, Spectrum};
    use crate::{denoise::NoiseModel, render::manual::Luminance};

    fn luma35() -> Luminance {
        Luminance {
            amount: 0.35,
            detail: 0.0,
            contrast: 0.0,
            smooth_mottling: false,
            smooth_bayer_shadows: false,
        }
    }

    #[test]
    fn vst_dct_limits_undershoot_on_discs_and_rotated_edges_across_grid_offsets() {
        let (w, h) = (48usize, 48usize);
        let nm = NoiseModel::from_iso(Some(500));
        let bg = 0.025f32;
        let fg = 0.90f32;

        // 1. Small bright discs (diameters 1, 3, 5 px) at all 4x4 block offsets.
        for diam in [1usize, 3, 5] {
            let r2 = ((diam as f32) * 0.5).powi(2);
            for oy in 0..4 {
                for ox in 0..4 {
                    let (cx, cy) = (20.0 + ox as f32, 20.0 + oy as f32);
                    let mut y = vec![bg; w * h];
                    for j in 0..h {
                        for i in 0..w {
                            let d2 = (i as f32 - cx).powi(2) + (j as f32 - cy).powi(2);
                            if d2 <= r2.max(0.25) {
                                y[j * w + i] = fg;
                            }
                        }
                    }
                    let removed =
                        correction(&y, w, (0, 0), luma35(), Spectrum::Bayer, Some(nm), None)
                            .unwrap();
                    let (ys, rs) = (&y[..], &removed[..]);
                    let min_bg = (8..h - 8)
                        .flat_map(|j| (8..w - 8).map(move |i| ys[j * w + i] - rs[j * w + i]))
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        min_bg >= bg - 0.008,
                        "disc d={diam} offset=({ox},{oy}) rang below bg: min={min_bg:.5} bg={bg}"
                    );
                }
            }
        }

        // 2. Rotated step edges (25°, 45°, 65°) at all 4 px phase offsets.
        for deg in [25.0f32, 45.0, 65.0] {
            let (s, c) = deg.to_radians().sin_cos();
            for off in 0..4 {
                let mut y = vec![bg; w * h];
                for j in 0..h {
                    for i in 0..w {
                        let d = (i as f32 - (24.0 + off as f32)) * c + (j as f32 - 24.0) * s;
                        if d >= 0.0 {
                            y[j * w + i] = fg;
                        }
                    }
                }
                let removed =
                    correction(&y, w, (0, 0), luma35(), Spectrum::Bayer, Some(nm), None).unwrap();
                let (ys, rs) = (&y[..], &removed[..]);
                let min_bg = (8..h - 8)
                    .flat_map(|j| (8..w - 8).map(move |i| ys[j * w + i] - rs[j * w + i]))
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    min_bg >= bg - 0.008,
                    "edge {deg}° off={off} rang below bg: min={min_bg:.5} bg={bg}"
                );
            }
        }
    }

    #[test]
    fn vst_dct_preserves_flat_mean_near_black_and_matches_non_aligned_crops() {
        let (w, h) = (64usize, 64usize);
        let nm = NoiseModel::from_iso(Some(3200));
        for &level in &[0.008f32, 0.08] {
            let sig = nm.sigma(level);
            let mut seed = 1337u32;
            let y: Vec<f32> = (0..w * h)
                .map(|_| {
                    let mut sum = 0.0f32;
                    for _ in 0..4 {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        sum += ((seed >> 8) as f32) / (1u32 << 24) as f32 - 0.5;
                    }
                    level + sum * (12.0f32 / 4.0).sqrt() * sig
                })
                .collect();
            let removed =
                correction(&y, w, (0, 0), luma35(), Spectrum::Bayer, Some(nm), None).unwrap();
            let (mut in_sum, mut out_sum, mut cnt) = (0.0f64, 0.0f64, 0usize);
            for j in 8..h - 8 {
                for i in 8..w - 8 {
                    let k = j * w + i;
                    in_sum += f64::from(y[k]);
                    out_sum += f64::from(y[k] - removed[k]);
                    cnt += 1;
                }
            }
            let drift = ((out_sum - in_sum) / cnt as f64).abs();
            assert!(
                drift < 2e-4,
                "flat mean drifted at level={level}: drift={drift:.6}"
            );

            // Non-multiple-of-4 crop parity check.
            let (ox, oy, cw, ch) = (13usize, 11usize, 38usize, 38usize);
            let mut sub = Vec::with_capacity(cw * ch);
            for j in oy..oy + ch {
                sub.extend_from_slice(&y[j * w + ox..j * w + ox + cw]);
            }
            let crop_rem = correction(
                &sub,
                cw,
                (ox, oy),
                luma35(),
                Spectrum::Bayer,
                Some(nm),
                None,
            )
            .unwrap();
            for j in 8..ch - 8 {
                for i in 8..cw - 8 {
                    let a = removed[(oy + j) * w + (ox + i)];
                    let b = crop_rem[j * cw + i];
                    assert_eq!(a, b, "crop mismatch at ({i},{j}): {a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn smooth_rational_shrinkage_preserves_low_contrast_diagonal_detail_without_patchiness() {
        let (w, h) = (64usize, 64usize);
        let nm = NoiseModel::from_iso(Some(3200));
        let base = 0.15f32;
        let sig = nm.sigma(base);
        let amp = 1.6 * sig;
        let mut seed = 42u32;
        let mut y = vec![0.0f32; w * h];
        let mut clean = vec![0.0f32; w * h];
        for j in 0..h {
            for i in 0..w {
                let wave = amp * (((i + j) as f32) * std::f32::consts::FRAC_PI_2).sin();
                clean[j * w + i] = wave;
                let mut sum = 0.0f32;
                for _ in 0..4 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    sum += ((seed >> 8) as f32) / (1u32 << 24) as f32 - 0.5;
                }
                y[j * w + i] = base + wave + sum * 1.732 * sig;
            }
        }
        let removed = correction(&y, w, (0, 0), luma35(), Spectrum::Bayer, Some(nm), None).unwrap();
        let (mut dot, mut norm) = (0.0f64, 0.0f64);
        for j in 8..h - 8 {
            for i in 8..w - 8 {
                let k = j * w + i;
                dot += f64::from(y[k] - removed[k] - base) * f64::from(clean[k]);
                norm += f64::from(clean[k]) * f64::from(clean[k]);
            }
        }
        let retained = dot / norm;
        assert!(
            retained > 0.55,
            "low-contrast diagonal wave over-wiped: retained={retained:.3}"
        );
    }
}
