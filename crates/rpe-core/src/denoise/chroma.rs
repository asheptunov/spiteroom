//! Preserve color boundaries that the V1 luminance guide cannot see.

#[path = "light_ranges.rs"]
mod light_ranges;
#[path = "light_step.rs"]
mod light_step;

use super::{
    is_cancelled, radius, stronger::Pair, AtomicBool, Calibration, ColorFilter, DenoiseApply,
    DenoisePlanes, SCALE,
};
use crate::{DevelopSettings, ProcessVersion};
use rayon::prelude::*;

pub(crate) fn chroma_sensitivity(iso: Option<u32>) -> f32 {
    (iso.unwrap_or(400) as f32 / 100.).clamp(1., 64.)
}

pub(crate) fn chroma_variance(sensitivity: f32, level: f32) -> f32 {
    sensitivity * (0.00018 * level.max(0.) + 0.000002)
}

pub(crate) struct Tuning {
    pub variance: f32,
    pub smoothness: f32,
    pub filter: ColorFilter,
    limit_edge_tint: bool,
    smooth_edge_support: bool,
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
            limit_edge_tint: settings.limit_edge_tint,
            smooth_edge_support: settings.smooth_edge_support,
            filter: ColorFilter {
                limit_spread: settings.process_version == ProcessVersion::V2
                    && settings.limit_color_spread,
                smooth: settings.process_version == ProcessVersion::V2
                    && settings.smooth_color_steps,
                chroma_pyramid: settings.process_version == ProcessVersion::V2
                    && settings.balance_xtrans_guide
                    && settings.limit_color_spread
                    && settings.smooth_color_steps
                    && settings.smooth_edge_support
                    && settings.smooth_halo_guard,
            },
            protect_fringes: settings.process_version == ProcessVersion::V2
                && settings.protect_color_fringes,
            protect_points: settings.process_version == ProcessVersion::V2
                && settings.preserve_point_colors,
        }
    }

    fn blend_scales(
        &self,
        p: &DenoisePlanes,
        color_amount: f32,
        rows: usize,
        [base_r, base_b]: [&[f32]; 2],
        calib: &Calibration,
        cancel: Option<&AtomicBool>,
    ) -> Option<Pair> {
        // Crossfade two spatial scales, so even small slider steps work
        // without rounding the requested adjustment to a whole box radius.
        let scale = (color_amount / 25.).max(1.);
        let wider = self.smoothness > 0.;
        let radius = self
            .filter
            .reach(calib.chroma_nr_radius * if wider { 2. } else { 0.5 }, scale);
        let eps = (calib.chroma_nr_epsilon * scale).max(1e-8);
        // A wide secondary target alone must not switch on edge protection
        // at Color 25. Its own reach may also be shorter than the primary's.
        let gain = if color_amount > 25. {
            let primary = self.filter.reach(calib.chroma_nr_radius, scale);
            self.filter
                .spread_gain(calib.chroma_nr_radius, primary.min(radius))
        } else {
            0.
        };
        let [mut cr, mut cb] = p.guided_color(radius, eps, gain, rows, cancel)?;
        cr.par_chunks_mut(p.qw)
            .zip(cb.par_chunks_mut(p.qw))
            .enumerate()
            .try_for_each(|(y, (rr, bb))| {
                if is_cancelled(cancel) {
                    return None;
                }
                for x in 0..p.qw {
                    let k = y * p.qw + x;
                    let mut amount = self.smoothness.abs();
                    if wider {
                        // Don't extend a halo beyond the immediate edge where the
                        // same-side test below operates. Large color disagreement
                        // rejects the wide estimate for both components together.
                        let difference =
                            |r: f32, b: f32| (r - p.raw_cr[k]).powi(2) + (b - p.raw_cb[k]).powi(2);
                        let center = difference(rr[x], bb[x]);
                        let limit = (0.025 + 0.10 * p.y[k]).powi(2);
                        amount *= radius::interpolate(radius, |radius| {
                            let mut d = center;
                            let reach = 2 * radius;
                            for neighbor in [
                                y * p.qw + x.saturating_sub(reach),
                                y * p.qw + (x + reach).min(p.qw - 1),
                                y.saturating_sub(reach) * p.qw + x,
                                (y + reach).min(p.qh - 1) * p.qw + x,
                            ] {
                                d = d.max(difference(p.raw_cr[neighbor], p.raw_cb[neighbor]));
                            }
                            1. - crate::render::smoothstep(limit, 4. * limit, d)
                        });
                    }
                    rr[x] = base_r[k] + amount * (rr[x] - base_r[k]);
                    bb[x] = base_b[k] + amount * (bb[x] - base_b[k]);
                }
                Some(())
            })?;
        // The smoothness blend belongs to this render only.
        Some(std::sync::Arc::new([cr, cb]))
    }
}

#[derive(Default)]
pub(super) struct EdgeGuard {
    ranges: Option<Box<light_ranges::LightRanges>>,
    pub(super) xtrans_grid: Option<super::xtrans::Grid>,
    sensitivity: f32,
    replacement_floor: f32,
    fade: f32,
    tint_strength: f32,
    smooth_edge_support: bool,
    pub(super) smooth_halo_guard: bool,
    // Only non-neutral Smoothness needs another pair for the Color 25 anchor.
    anchor: Option<Pair>,
    /// Built last, from the chroma targets the render samples.
    pub(super) cells: Option<super::cells::Cells>,
    protect_fringes: bool,
    protect_points: bool,
}

impl DenoiseApply<'_> {
    pub(crate) fn scale_edge_guard(&mut self, code_step: f32) {
        if let Some(guard) = self.edge_guard.as_mut() {
            if guard.smooth_edge_support {
                // Scale squared-distance floors by the white-balanced sensor
                // step. At unit gains this is 1/8 for 10 bits, 1/32 for 12.
                guard.replacement_floor = (128. * code_step).min(1.);
            }
        }
    }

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
            if tuning.filter.smooth {
                guard.smooth_edge_support = tuning.smooth_edge_support;
                guard.smooth_halo_guard = tuning.filter.chroma_pyramid;
                // Transition over approximately one default radius step.
                guard.fade = ((pass.color_amount - 25.) / 8.).clamp(0., 1.);
                if tuning.limit_edge_tint {
                    // Only trust a local color estimate on sufficiently clean samples.
                    guard.tint_strength =
                        guard.fade * (1. - crate::render::smoothstep(2., 8., guard.sensitivity));
                }
                if !guard.smooth_edge_support
                    && guard.fade > 0.
                    && guard.fade < 1.
                    && tuning.smoothness != 0.
                {
                    let p = pass.planes;
                    guard.anchor = Some(tuning.blend_scales(
                        p,
                        25.,
                        pass.target_rows,
                        [&p.default_cr, &p.default_cb],
                        calib,
                        cancel,
                    )?);
                }
            }
        }
        if pass
            .edge_guard
            .as_ref()
            .is_some_and(|g| g.smooth_halo_guard)
        {
            super::chroma_pyramid::attach(&mut pass, iso, &tuning, calib, cancel)?;
            return Some(pass);
        }
        if tuning.smoothness == 0. {
            return Some(pass);
        }
        pass.stronger = Some(tuning.blend_scales(
            pass.planes,
            pass.color_amount,
            pass.target_rows,
            pass.color_planes(),
            calib,
            cancel,
        )?);
        Some(pass)
    }

    /// Joint guidance is opt-in. The original process keeps its exact guided
    /// targets, bilinear reconstruction and arithmetic.
    pub(crate) fn protect_color_edges(mut self, iso: Option<u32>) -> Self {
        self.edge_guard = Some(EdgeGuard {
            sensitivity: chroma_sensitivity(iso),
            ..Default::default()
        });
        self
    }
}

impl EdgeGuard {
    pub(super) fn variance(&self, l: f32) -> f32 {
        chroma_variance(self.sensitivity, l)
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
        // A single bright neighbor rules out a point. Most samples fail
        // this cheaper bound before reading the rest of the ring.
        if l - p.y[iy * p.qw + ix - 3] <= 0.25 * l + 0.02 {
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
        let fallback = || self.local_target(p, (x, y), [l, cr, cb], target, var);
        let Some((prediction, remaining)) =
            self.across_light_step(p, (x, y), [l, cr, cb], target, var)
        else {
            return fallback();
        };
        if remaining == 0. {
            return prediction;
        }
        let near = fallback();
        std::array::from_fn(|i| prediction[i] + (near[i] - target[i]) * remaining)
    }

    fn local_target(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        [l, cr, cb]: [f32; 3],
        target: [f32; 2],
        var: f32,
    ) -> [f32; 2] {
        let sq = |v: f32| v * v;
        let (ix, iy) = (x / SCALE, y / SCALE);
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
