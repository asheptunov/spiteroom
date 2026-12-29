//! Generalized square-root variance-stabilizing transform (VST) and noise-capped
//! 8×8 DCT AC shrinkage for V2 manual Luminance NR (#674).
//!
//! Running AC shrinkage in `f(y) = sqrt(y + c) - sqrt(c)` (with C^1 linear
//! extension for negative black-subtracted read noise) equalizes shot+read
//! noise variance across brightness and stops bright specular impulses or sharp
//! diagonal edges from ringing into deep shadows. Capping per-block MAD sigma
//! against the full-frame [`NoiseModel`] prevents high-contrast 8×8 blocks from
//! inflating sigma by 10–90× and wiping out real detail.

use crate::denoise::v2_0::NoiseModel;
use crate::render::luma_candidate::dct::{
    bayer, flat_weight, midband, project, wide_delta, Block, N,
};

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
    let v_cap = nm.cap_multiplier() * nm.vst_sigma();
    let v_sig = v_mad.min(v_cap).max(1e-8);

    vf[0][0] = 0.0;
    for ((coeff, weight), knee) in vf
        .as_flattened_mut()
        .iter_mut()
        .zip(scales.as_flattened())
        .zip(knees.as_flattened())
    {
        *coeff *= (knee - coeff.abs() * weight / v_sig).clamp(0.0, 1.0);
    }

    let v_res = project(inverse, &project(inverse, &vf));
    let mut d = [[0.0f32; N]; N];
    let mut sum_d = 0.0f32;
    for j in 0..N {
        for i in 0..N {
            let denoised_y = from_vst(vst_in[j][i] - v_res[j][i], c, sc, two_sc);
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
    let cap_sigma = mad_sigma
        .min(nm.cap_multiplier() * nm.sigma(mean))
        .max(1e-8);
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
