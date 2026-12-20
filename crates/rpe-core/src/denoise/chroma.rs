//! Preserve color boundaries that the V1 luminance guide cannot see.

use super::{DenoiseApply, DenoisePlanes, SCALE};

pub(super) struct EdgeGuard {
    sensitivity: f32,
}

impl DenoiseApply<'_> {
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
