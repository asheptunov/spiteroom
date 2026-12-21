//! Preserve color boundaries that the V1 luminance guide cannot see.

use super::{is_cancelled, AtomicBool, Calibration, DenoiseApply, DenoisePlanes, SCALE};
use crate::{DevelopSettings, ProcessVersion};

pub(crate) struct Tuning {
    pub variance: f32,
    pub smoothness: f32,
    pub limit_color_spread: bool,
    protect_fringes: bool,
    protect_points: bool,
}

impl Tuning {
    pub fn new(settings: &DevelopSettings, local: Option<f32>) -> Self {
        let normalize = |v: f32| {
            if settings.process_version == ProcessVersion::V2 && local.is_none() && v.is_finite() {
                (v.clamp(0., 100.) - 50.) / 50.
            } else {
                0.
            }
        };
        // At high Detail, a smaller color difference can identify an edge.
        // Keep the noise estimate and the multiscale reach independent.
        Self {
            variance: (-2. * normalize(settings.color_detail)).exp2(),
            smoothness: normalize(settings.color_smoothness),
            limit_color_spread: settings.process_version == ProcessVersion::V2
                && settings.limit_color_spread,
            protect_fringes: settings.process_version == ProcessVersion::V2
                && settings.protect_color_fringes,
            protect_points: settings.process_version == ProcessVersion::V2
                && settings.preserve_point_colors,
        }
    }
}

pub(super) struct EdgeGuard {
    pub(super) xtrans_grid: Option<super::xtrans::Grid>,
    sensitivity: f32,
    protect_fringes: bool,
    protect_points: bool,
}

impl DenoiseApply<'_> {
    pub(crate) fn tune_color(
        self,
        iso: Option<u32>,
        tuning: Tuning,
        calib: &Calibration,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let mut pass = self.protect_color_edges(iso);
        if pass.color_strength <= 0. {
            return Some(pass);
        }
        if let Some(guard) = pass.edge_guard.as_mut() {
            guard.sensitivity *= tuning.variance;
            guard.protect_fringes = tuning.protect_fringes;
            guard.protect_points = tuning.protect_points;
        }
        if tuning.smoothness == 0. {
            return Some(pass);
        }
        // Crossfade two spatial scales, so even small slider steps work
        // without rounding the requested adjustment to a whole box radius.
        let p = pass.planes;
        let scale = (pass.color_amount / 25.).max(1.);
        let wider = tuning.smoothness > 0.;
        let radius = (calib.chroma_nr_radius * scale * if wider { 2. } else { 0.5 })
            .round()
            .max(1.) as usize;
        let eps = (calib.chroma_nr_epsilon * scale).max(1e-8);
        // A wide secondary target alone must not switch on edge protection
        // at Color 25. Its own reach may also be shorter than the primary's.
        let base = if tuning.limit_color_spread && pass.color_amount > 25. {
            (calib.chroma_nr_radius * scale).round() as usize
        } else {
            0
        };
        let [mut cr, mut cb] = p.guided_color(radius, eps, base, cancel)?;
        let [base_r, base_b] = pass.color_planes();
        for y in 0..p.qh {
            if is_cancelled(cancel) {
                return None;
            }
            for x in 0..p.qw {
                let k = y * p.qw + x;
                let mut amount = tuning.smoothness.abs();
                if wider {
                    // Don't extend a halo beyond the immediate edge where the
                    // same-side test below operates. Large color disagreement
                    // rejects the wide estimate for both components together.
                    let difference =
                        |r: f32, b: f32| (r - p.raw_cr[k]).powi(2) + (b - p.raw_cb[k]).powi(2);
                    let mut d = difference(cr[k], cb[k]);
                    let reach = 2 * radius;
                    for neighbor in [
                        y * p.qw + x.saturating_sub(reach),
                        y * p.qw + (x + reach).min(p.qw - 1),
                        y.saturating_sub(reach) * p.qw + x,
                        (y + reach).min(p.qh - 1) * p.qw + x,
                    ] {
                        d = d.max(difference(p.raw_cr[neighbor], p.raw_cb[neighbor]));
                    }
                    let limit = (0.025 + 0.10 * p.y[k]).powi(2);
                    amount *= 1. - crate::render::smoothstep(limit, 4. * limit, d);
                }
                cr[k] = base_r[k] + amount * (cr[k] - base_r[k]);
                cb[k] = base_b[k] + amount * (cb[k] - base_b[k]);
            }
        }
        // The smoothness blend belongs to this render only.
        pass.stronger = Some(std::sync::Arc::new([cr, cb]));
        Some(pass)
    }

    /// Joint guidance is opt-in. The original process keeps its exact guided
    /// targets, bilinear reconstruction and arithmetic.
    pub(crate) fn protect_color_edges(mut self, iso: Option<u32>) -> Self {
        let sensitivity = (iso.unwrap_or(400) as f32 / 100.).clamp(1., 64.);
        self.edge_guard = Some(EdgeGuard {
            xtrans_grid: None,
            sensitivity,
            protect_fringes: false,
            protect_points: false,
        });
        self
    }
}

impl EdgeGuard {
    pub(super) fn variance(&self, l: f32) -> f32 {
        self.sensitivity * (0.00018 * l.max(0.) + 0.000002)
    }
    // A small light can have no other samples at its peak brightness.
    // Require both a darker surround and agreement from nearby sensor
    // blocks. A chroma speck on a uniform surface lacks that support.
    fn point_weight(
        p: &DenoisePlanes,
        ix: usize,
        iy: usize,
        [l, cr, cb]: [f32; 3],
        var: f32,
    ) -> f32 {
        let power = cr * cr + cb * cb;
        if l <= 0.025 || power <= 9. * var || ix < 3 || iy < 3 || ix + 3 >= p.qw || iy + 3 >= p.qh {
            return 0.;
        }
        let mut surround = 0.0_f32;
        for y in [iy - 3, iy, iy + 3] {
            for x in [ix - 3, ix, ix + 3] {
                if (x, y) != (ix, iy) {
                    surround = surround.max(p.y[y * p.qw + x]);
                }
            }
        }
        let lift = l - surround;
        let threshold = (0.25 * l + 0.02).max(4. * var.sqrt());
        if lift <= threshold {
            return 0.;
        }
        let mut support = 0.;
        for y in iy - 1..=iy + 1 {
            for x in ix - 1..=ix + 1 {
                let k = y * p.qw + x;
                let evidence = (p.raw_cr[k] * cr + p.raw_cb[k] * cb) / power;
                let bright = (p.y[k] - surround) / lift;
                support += (evidence.min(bright) * 8.).clamp(0., 1.);
            }
        }
        ((support - 1.) * 1.5).clamp(0., 1.)
            * ((lift / threshold - 1.) * 0.75).clamp(0., 1.)
            * (power / (9. * var) - 1.).clamp(0., 1.)
    }

    /// At a brightness step, a quarter-resolution block can sample more
    /// of the bright surface at red sites than at blue sites. Use nearby
    /// block means from the pixel's side of the edge to check the guided
    /// result. Fade each tap by its distance from the pixel, so a block
    /// entering the neighborhood cannot produce a four-pixel staircase.
    fn across_light_step(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        [l, cr, cb]: [f32; 3],
        target: [f32; 2],
        noise: f32,
    ) -> Option<[f32; 2]> {
        let (ix, iy) = (x / SCALE, y / SCALE);
        let k = iy * p.qw + ix;
        let threshold = (0.16 * l.max(0.) + 0.01).powi(2) + 36. * noise;
        let d2 = |u: f32, v: f32| (u - v).powi(2);
        let drift = d2(p.raw_cr[k], target[0]) + d2(p.raw_cb[k], target[1]);
        // Broad chroma drift is reliable on clean captures. For a noisy
        // source, require stronger evidence before replacing its denoised
        // color with a much smaller neighborhood.
        let floor = (self.sensitivity / 16.).clamp(0.1, 3.) * noise;
        if drift < floor && d2(p.y[k], l) < threshold {
            return None;
        }
        // A strong Color amount can spread a cast well beyond the
        // immediate transition. Check coarse luminance around each scale.
        let across = |radius: usize| {
            let left = ix.saturating_sub(radius);
            let right = (ix + radius).min(p.qw - 1);
            let above = iy.saturating_sub(radius) * p.qw;
            let below = (iy + radius).min(p.qh - 1) * p.qw;
            [
                iy * p.qw + left,
                iy * p.qw + right,
                above + ix,
                below + ix,
                above + left,
                above + right,
                below + left,
                below + right,
            ]
            .into_iter()
            .any(|i| d2(p.y[i], l) > threshold)
        };
        if !across(2) && !across(5) && !across(10) && !across(16) {
            return None;
        }
        let u = (x as f32 - 1.5) / SCALE as f32;
        let v = (y as f32 - 1.5) / SCALE as f32;
        let mut support = 0.;
        let mut sum = [0.; 2];
        let mut different = 0.;
        for j in iy.saturating_sub(2)..=(iy + 2).min(p.qh - 1) {
            let wy = (1. - d2(j as f32, v) / 6.25).max(0.);
            for i in ix.saturating_sub(2)..=(ix + 2).min(p.qw - 1) {
                let k = j * p.qw + i;
                let spatial = wy * (1. - d2(i as f32, u) / 6.25).max(0.);
                let error = d2(p.y[k], l) / threshold;
                different += spatial * (error - 1.).clamp(0., 1.);
                let w = spatial * (1. - error * 3.).max(0.).powi(2);
                support += w;
                sum[0] += w * p.raw_cr[k];
                sum[1] += w * p.raw_cb[k];
            }
        }
        if support <= 1. {
            return None;
        }
        let delta = [sum[0] / support - target[0], sum[1] / support - target[1]];
        let motion = delta[0] * delta[0] + delta[1] * delta[1];
        let dot = (cr - target[0]) * delta[0] + (cb - target[1]) * delta[1];
        let strength = ((motion - floor) / (noise + floor)).clamp(0., 1.);
        let weight = ((support - 1.) / 2.).min(1.)
            * (1.5 * dot / (motion + floor)).clamp(0., 1.)
            * different.max(strength).min(1.);
        if weight <= 0. {
            return None;
        }
        Some(std::array::from_fn(|i| target[i] + weight * delta[i]))
    }

    /// The low-resolution regression is reliable on smooth surfaces but
    /// misses isoluminant boundaries. For a suspect prediction, gather local
    /// support in as-shot Y/Cr/Cb. Trust only coherent groups of samples.
    /// An isolated chroma spike should still get the original correction.
    pub(super) fn refine(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        [l, cr, cb]: [f32; 3],
        target: [f32; 2],
    ) -> [f32; 2] {
        // Approximate shot + read noise in white-balanced linear camera RGB.
        // This is a rejection scale, independent of the user's Color amount.
        let var = self.variance(l);
        let filtered = self.edge_target(p, (x, y), [l, cr, cb], target, var);
        if !self.protect_points {
            return filtered;
        }
        let weight = Self::point_weight(p, x / SCALE, y / SCALE, [l, cr, cb], var);
        [
            filtered[0] + weight * (cr - filtered[0]),
            filtered[1] + weight * (cb - filtered[1]),
        ]
    }

    fn edge_target(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        [l, cr, cb]: [f32; 3],
        target: [f32; 2],
        var: f32,
    ) -> [f32; 2] {
        let sq = |v: f32| v * v;
        let (ix, iy) = (x / SCALE, y / SCALE);
        if let Some(prediction) = self.across_light_step(p, (x, y), [l, cr, cb], target, var) {
            return prediction;
        }
        // A regression at quarter resolution can transfer the color of a
        // clipped background onto fine, darker detail. Suppress excess
        // chroma only near a much brighter neighbor. Attenuate the guided
        // estimate instead of bringing back the original color noise.
        let limit = sq(0.25 * l) + var / 4.;
        let power = sq(target[0]) + sq(target[1]);
        let source = sq(cr) + sq(cb);
        let target = if self.protect_fringes && power > limit && power > source {
            let peak = [iy.saturating_sub(2), iy, (iy + 2).min(p.qh - 1)]
                .into_iter()
                .flat_map(|j| {
                    [ix.saturating_sub(2), ix, (ix + 2).min(p.qw - 1)].map(|i| p.y[j * p.qw + i])
                })
                .fold(l, f32::max);
            let threshold = sq(0.16 * l.max(0.) + 0.01) + 36. * var;
            let strength = ((sq(peak - l) / threshold - 4.) / 12.).clamp(0., 1.);
            let growth = 1. - source / power;
            let scale = 1. - strength * growth * (1. - limit / power);
            target.map(|v| scale * v)
        } else {
            target
        };
        let discrepancy = sq(cr - target[0]) + sq(cb - target[1]);
        if discrepancy <= 4. * var {
            return target;
        }
        let mut support = 0.;
        let mut opposite = 0.;
        let mut sum = [0.; 2];
        for j in iy.saturating_sub(1)..=(iy + 1).min(p.qh - 1) {
            for i in ix.saturating_sub(1)..=(ix + 1).min(p.qw - 1) {
                let k = j * p.qw + i;
                let dc = sq(cr - p.raw_cr[k]) + sq(cb - p.raw_cb[k]);
                let dl = sq(l - p.y[k]);
                // Require a second color at similar brightness. Otherwise
                // a textured neutral and a noisy center can mimic an edge.
                opposite += ((dc - 4. * dl) / (36. * var) - 1.).clamp(0., 1.);
                let distance = dc + 0.25 * dl;
                let weight = sq((1. - distance / (16. * var)).max(0.));
                support += weight;
                sum[0] += weight * p.raw_cr[k];
                sum[1] += weight * p.raw_cb[k];
            }
        }
        if support <= 1. || opposite <= 1. {
            return target;
        }
        let consistency = ((support.min(opposite) - 1.) * 0.5).min(1.);
        let correction = ((discrepancy / var - 4.) / 12.).min(1.) * consistency;
        std::array::from_fn(|i| target[i] + correction * (sum[i] / support - target[i]))
    }
}
