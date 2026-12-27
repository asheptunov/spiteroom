//! Keep native Color continuous when the predicted tint changes sides
//! of a brightness boundary. Return the prediction and the share of the
//! ordinary local correction that should still be applied.
use super::{DenoisePlanes, EdgeGuardV2_0, SCALE};
use crate::denoise::v2_0::{
    cells::{straddle_at, Cells},
    chroma_pyramid::purity,
};
use crate::render::smoothstep;

#[inline]
fn d2(u: f32, v: f32) -> f32 {
    (u - v).powi(2)
}

#[allow(clippy::too_many_arguments)]
fn local_support(
    p: &DenoisePlanes,
    cells: Option<&Cells>,
    (x, y): (usize, usize),
    (ix, iy): (usize, usize),
    [l, cr, cb]: [f32; 3],
    threshold: f32,
    noise: f32,
    smooth_halo: bool,
    need_power: bool,
) -> (f32, [f32; 2], f32, f32) {
    let u = (x as f32 - 1.5) / SCALE as f32;
    let v = (y as f32 - 1.5) / SCALE as f32;
    let mut support = 0.;
    let mut sum = [0.; 2];
    let mut power = 0.;
    let mut different = 0.;
    let lp = l.max(0.0);
    let y_inv = threshold.recip();
    let c_inv = ((0.018 + 0.075 * lp).powi(2) + 36.0 * noise).recip();
    for j in iy.saturating_sub(2)..=(iy + 2).min(p.qh - 1) {
        let wy = (1. - d2(j as f32, v) / 6.25).max(0.);
        for i in ix.saturating_sub(2)..=(ix + 2).min(p.qw - 1) {
            let k = j * p.qw + i;
            let spatial = wy * (1. - d2(i as f32, u) / 6.25).max(0.);
            let error = d2(p.y[k], l) / threshold;
            different += spatial * (error - 1.).clamp(0., 1.);
            let (chroma_err, wp) = if smooth_halo {
                (
                    (d2(p.raw_cr[k], cr) + d2(p.raw_cb[k], cb)) / (36. * noise),
                    purity(straddle_at(cells, p, i, j), y_inv, c_inv),
                )
            } else {
                (0., 1.)
            };
            let w = spatial * wp * (1. - error * 3.).max(0.).powi(2) * (1. - chroma_err).max(0.);
            support += w;
            if need_power {
                power += w * (p.raw_cr[k].powi(2) + p.raw_cb[k].powi(2));
            }
            sum[0] += w * p.raw_cr[k];
            sum[1] += w * p.raw_cb[k];
        }
    }
    (support, sum, power, different)
}

impl EdgeGuardV2_0 {
    /// At a brightness step, a quarter-resolution block can sample more
    /// of the bright surface at red sites than at blue sites. Use nearby
    /// block means from the pixel's side of the edge to check the guided
    /// result. Fade each tap by its distance from the pixel, so a block
    /// entering the neighborhood cannot produce a four-pixel staircase.
    pub(super) fn across_light_step(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        [l, cr, cb]: [f32; 3],
        target: [f32; 2],
        noise: f32,
    ) -> Option<([f32; 2], f32)> {
        let (ix, iy) = (x / SCALE, y / SCALE);
        let k = iy * p.qw + ix;
        let nyq_var = crate::denoise::moire::extra_variance(p, k);
        let c_noise = noise + nyq_var;
        let threshold = (0.16 * l.max(0.) + 0.01).powi(2) + 36. * noise;
        let drift = d2(p.raw_cr[k], target[0]) + d2(p.raw_cb[k], target[1]);
        // Broad chroma drift is reliable on clean captures. For a noisy or
        // Nyquist-aliased source, require stronger evidence before replacing
        // its denoised color with a much smaller neighborhood (#668).
        let floor = ((self.sensitivity / 16.).clamp(0.1, 3.) * noise).max(nyq_var);
        let light = d2(p.y[k], l);
        let same_light = light < threshold;
        let smooth = self.smooth_edge_support;
        let smooth_halo = smooth && self.smooth_halo_guard;
        let anchored = !smooth && self.fade > 0. && self.fade < 1.;
        // Legacy edits keep the single-cell early exit; revised edits check
        // the O(1) supercell luminance extrema first so 4×4 noise never punches
        // holes inside a fading halo.
        if !smooth_halo {
            if smooth {
                if self.tint_strength == 0. && drift <= 0.15 * floor && light <= 0.35 * threshold {
                    return None;
                }
            } else if self.fade == 0. && drift < floor && same_light {
                return None;
            }
        }
        let peak = super::light_ranges::peak_distance(
            self.ranges.as_deref(),
            p,
            ix,
            iy,
            l,
            threshold,
            smooth_halo,
        );
        let full = peak > threshold;
        if !full && (!smooth || peak <= 0.5 * threshold) {
            return None;
        }
        let (support, sum, power, different) = local_support(
            p,
            self.cells.as_ref(),
            (x, y),
            (ix, iy),
            [l, cr, cb],
            threshold,
            c_noise,
            smooth_halo,
            self.tint_strength > 0.,
        );
        if support <= 1. {
            return None;
        }
        // Only soften decisions near sensor white. A very different
        // chroma across the step is real color separation, where the
        // original edge protection should retain its full strength.
        let scale = if self.replacement_floor > 0. && l > 0.85 {
            let correction = d2(cr, target[0]) + d2(cb, target[1]);
            self.replacement_floor
                * smoothstep(0.85, 1., l)
                * (1. - smoothstep(0.01 * l * l, 0.04 * l * l, correction))
        } else {
            0.
        };
        // Share the same spatial support between the moving target and
        // the fixed Color 25 decision, including on signed guides.
        let measure = |target: [f32; 2]| {
            let delta = [sum[0] / support - target[0], sum[1] / support - target[1]];
            let motion = delta[0] * delta[0] + delta[1] * delta[1];
            let dot = (cr - target[0]) * delta[0] + (cb - target[1]) * delta[1];
            let strength = if smooth_halo {
                // The 5×5 same-side neighborhood averages ~10 quarter-res cells,
                // so a coherent halo well below single-cell `floor` is still real
                // and must not rebound as a detached ghost band farther out.
                ((motion - 0.15 * floor) / (0.35 * c_noise + 0.85 * floor)).clamp(0., 1.)
            } else {
                ((motion - floor) / (c_noise + floor)).clamp(0., 1.)
            };
            // A one-code change can turn a tiny replacement around. Limit
            // how much that can suppress a larger ordinary Color correction.
            let mut denom = motion + floor;
            if scale > 0. {
                let correction = d2(cr, target[0]) + d2(cb, target[1]);
                denom = denom.max(scale * correction);
            }
            let weight = ((support - 1.) / 2.).min(1.)
                * (1.5 * dot / denom).clamp(0., 1.)
                * different.max(strength).min(1.);
            (delta, weight)
        };
        let (delta, weight) = measure(target);
        if !smooth && self.fade == 0. {
            if weight <= 0. {
                return None;
            }
            return Some((std::array::from_fn(|i| target[i] + weight * delta[i]), 0.));
        }
        // Returning immediately for any positive weight would abruptly
        // disable the ordinary edge correction. Fade that correction out
        // only as this one takes over. Reach full strength at the old
        // threshold. A block can straddle a saturated stripe and match
        // the diluted target even when its same-side neighbors agree.
        let gate = if smooth {
            let motion = delta[0].powi(2) + delta[1].powi(2);
            let upper = floor.max(0.5 * scale * motion);
            let evidence = if smooth_halo { motion } else { drift };
            smoothstep(0.15 * floor, upper, evidence).max(smoothstep(
                0.35 * threshold,
                threshold,
                light,
            ))
        } else if same_light {
            smoothstep(0., floor, drift)
        } else {
            1.
        };
        let mut amount = weight * gate;
        // A clean dark surface can have a small but consistent cast. Trust
        // a cluster of same-side samples even when one noisy pixel would
        // veto the correction. Keep the original estimate on colored detail.
        if self.tint_strength > 0. && support > 3. {
            let [r, b] = sum.map(|v| v / support);
            let variance = power / support - r * r - b * b;
            let disagreement = d2(r, cr) + d2(b, cb);
            let motion = delta[0] * delta[0] + delta[1] * delta[1];
            let drift = smoothstep(0.02 * c_noise, 0.15 * c_noise, motion);
            let confidence = different.max(drift).min(1.)
                * (1. - smoothstep(c_noise, 6. * c_noise, variance))
                * (1. - smoothstep(8. * c_noise, 25. * c_noise, disagreement))
                * smoothstep(3., 7., support);
            if confidence > amount {
                // Limit the additional chroma displacement near black.
                let bound = 0.00045 + 0.018 * l.max(0.);
                let cap = bound / (motion + bound * bound).sqrt();
                amount += self.tint_strength * cap * (confidence - amount);
            }
        }
        if smooth && !full {
            // Reach full strength at the existing threshold so a reliable
            // tint estimate is not weakened at noisy brightness edges.
            amount *= smoothstep(0.5 * threshold, threshold, peak);
        }
        let mut remaining = 1. - amount;
        if anchored {
            // Preserve the exact legacy branch at 25 without switching
            // branches as the *current* target moves. Fade the two weights
            // independently because the old guard could suppress both.
            let xy = (p.x0 + x, p.y0 + y);
            let planes: [&[f32]; 2] = match self.anchor.as_deref() {
                Some(t) => [&t.chroma[0], &t.chroma[1]],
                None => [&p.default_cr, &p.default_cb],
            };
            let sample = p.sample_planes(planes, xy.0, xy.1);
            let anchor = self.align_target(p, xy, l, planes, sample);
            let offset = d2(p.raw_cr[k], anchor[0]) + d2(p.raw_cb[k], anchor[1]);
            let active = (!same_light || offset >= floor) && measure(anchor).1 > 0.;
            let direct = if active { amount } else { 0. };
            let fallback = if active { 0. } else { 1. };
            amount = direct + self.fade * (amount - direct);
            remaining = fallback + self.fade * (remaining - fallback);
        }
        if amount == 0. && remaining == 1. {
            return None;
        }
        Some((
            std::array::from_fn(|i| target[i] + amount * delta[i]),
            remaining,
        ))
    }
}
