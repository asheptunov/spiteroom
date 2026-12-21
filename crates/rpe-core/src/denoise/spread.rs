//! Keep strong native Color from tinting the darker side of a brightness step.
//! Work on the quarter-resolution target before interpolation or mask blending.

use super::{is_cancelled, AtomicBool, DenoisePlanes};
use crate::render::smoothstep;
use rayon::prelude::*;

/// Quarter-resolution radius of the existing Color 25 target.
pub(super) const DEFAULT_RADIUS: usize = 3;

impl DenoisePlanes {
    pub(super) fn limit_spread(
        &self,
        cr: &mut [f32],
        cb: &mut [f32],
        mean: &[f32],
        radius: usize,
        base: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        if base <= DEFAULT_RADIUS {
            return Some(());
        }
        let gain = smoothstep(DEFAULT_RADIUS as f32, 6., base as f32);
        let (w, h) = (self.qw, self.qh);
        cr.par_chunks_mut(w)
            .zip(cb.par_chunks_mut(w))
            .enumerate()
            .try_for_each(|(y, (rr, bb))| {
                if is_cancelled(cancel) {
                    return None;
                }
                let up = y.saturating_sub(radius) * w;
                let down = (y + radius).min(h - 1) * w;
                for x in 0..w {
                    let left = x.saturating_sub(radius);
                    let right = (x + radius).min(w - 1);
                    // Two successive guided-filter boxes reach 2r. Four
                    // overlapping windows approximate Y at that scale without
                    // another full-plane blur or any scratch allocations.
                    let area = 0.25
                        * (mean[up + left]
                            + mean[up + right]
                            + mean[down + left]
                            + mean[down + right]);
                    let i = y * w + x;
                    let l = self.y[i].max(0.);
                    let limit = 0.002 + 0.10 * l;
                    if area - l <= limit {
                        continue;
                    }
                    // Require both the center and the small cross to be
                    // darker. Avoid reacting to an isolated noisy sample.
                    let taps = [
                        i,
                        y * w + x.saturating_sub(1),
                        y * w + (x + 1).min(w - 1),
                        y.saturating_sub(1) * w + x,
                        (y + 1).min(h - 1) * w + x,
                    ];
                    let nearby = taps.iter().map(|&j| self.y[j]).sum::<f32>() * 0.2;
                    let delta = area - l.max(nearby);
                    if delta <= limit {
                        continue;
                    }
                    // Favor the shorter Color 25 target on near-neutral
                    // surfaces. Leave strongly colored material alone.
                    let mut r = self.default_cr[i];
                    let mut b = self.default_cb[i];
                    let sat = (0.004 + l).powi(2);
                    let weight = gain
                        * smoothstep(limit, 2. * limit, delta)
                        * (1. - smoothstep(0.25 * sat, sat, r * r + b * b));
                    // A very bright step can contaminate even that target
                    // through the mosaic phase. Use nearby raw chroma only
                    // with enough samples at similar brightness. Signed
                    // guide values can give zero total support near black.
                    let high = 0.06 + 0.75 * l;
                    if mean[i] > l + high {
                        let mut sum = [0.; 3];
                        let q = 1. / (0.006 + 0.3 * l);
                        for j in taps {
                            let wt = (1. - ((self.y[j] - l) * q).powi(2)).max(0.);
                            sum[0] += wt * self.raw_cr[j];
                            sum[1] += wt * self.raw_cb[j];
                            sum[2] += wt;
                        }
                        let support =
                            smoothstep(2., 4., sum[2]) * smoothstep(high, 2. * high, mean[i] - l);
                        r += support * (sum[0] / sum[2].max(1.) - r);
                        b += support * (sum[1] / sum[2].max(1.) - b);
                    }
                    // Both channels take one bounded step toward lower
                    // chroma. A larger proposed cast is never accepted.
                    let original = rr[x] * rr[x] + bb[x] * bb[x];
                    let drop = original - r * r - b * b;
                    if drop <= 0. {
                        continue;
                    }
                    let weight = weight * smoothstep(0., 0.2 * original + 1e-10, drop);
                    rr[x] += weight * (r - rr[x]);
                    bb[x] += weight * (b - bb[x]);
                }
                Some(())
            })
    }
}
