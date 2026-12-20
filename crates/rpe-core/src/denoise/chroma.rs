//! Preserve color boundaries that the V1 luminance guide cannot see.

use super::{
    guided_filter, is_cancelled, AtomicBool, Calibration, DenoiseApply, DenoisePlanes, SCALE,
};
use crate::{DevelopSettings, ProcessVersion};

pub(crate) struct Tuning {
    pub variance: f32,
    pub smoothness: f32,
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
        }
    }
}

pub(super) struct EdgeGuard {
    sensitivity: f32,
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
        let filter = |plane: &[f32]| guided_filter(&p.y, plane, p.qw, p.qh, radius, eps, cancel);
        let mut cr = filter(&p.raw_cr)?;
        let mut cb = filter(&p.raw_cb)?;
        let base_r = pass.stronger_cr.as_deref().unwrap_or(&p.default_cr);
        let base_b = pass.stronger_cb.as_deref().unwrap_or(&p.default_cb);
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
        pass.stronger_cr = Some(cr);
        pass.stronger_cb = Some(cb);
        Some(pass)
    }

    /// Joint guidance is opt-in. The original process keeps its exact guided
    /// targets, bilinear reconstruction and arithmetic.
    pub(crate) fn protect_color_edges(mut self, iso: Option<u32>) -> Self {
        let sensitivity = (iso.unwrap_or(400) as f32 / 100.).clamp(1., 64.);
        self.edge_guard = Some(EdgeGuard { sensitivity });
        self
    }
}

impl EdgeGuard {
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
        let sq = |v: f32| v * v;
        // Approximate shot + read noise in white-balanced linear camera RGB.
        // This is a rejection scale, independent of the user's Color amount.
        let var = self.sensitivity * (0.00018 * l.max(0.) + 0.000002);
        let discrepancy = sq(cr - target[0]) + sq(cb - target[1]);
        if discrepancy <= 4. * var {
            return target;
        }
        let (ix, iy) = (x / SCALE, y / SCALE);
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
