//! Continuous recovery for neutral camera samples around sensor white.
use super::super::smoothstep;
use super::{Fix, Rgb, Sensor};

// As a measurement approaches white it becomes a lower bound. Relax
// that bound smoothly toward the highest balanced channel. The weakest
// remaining bound limits all lifts, so a real dark color or a signed
// sample keeps its hue. Never lower a channel, or infer above the same
// 4x ceiling as the ratio-based donor repair.
pub(in crate::render) fn recover(camera: Rgb, wb: Rgb, shoulder: Rgb) -> Rgb {
    if shoulder[0].max(shoulder[1]).max(shoulder[2]) <= 0.91 {
        return camera;
    }
    let balanced = [camera[0] * wb[0], camera[1] * wb[1], camera[2] * wb[2]];
    let peak = balanced[0].max(balanced[1]).max(balanced[2]);
    let mut floor = peak;
    for i in 0..3 {
        let t = smoothstep(0.91, 0.99, shoulder[i]);
        floor = floor.min(balanced[i] + t * (peak - balanced[i]));
    }
    if floor <= 0. {
        return camera;
    }
    std::array::from_fn(|i| {
        camera[i]
            + ((floor - balanced[i]) / wb[i])
                .max(0.)
                .min((4. - camera[i]).max(0.))
    })
}

pub(super) const START: f32 = 0.965;

// Estimate donors even when an occasional photosite lands a code below
// clipping. Fade near-clipped evidence in over the last few percent.
pub(super) fn support(source: &mut super::Block) -> Option<f32> {
    // With no reference channel below the shoulder a ratio is unreliable.
    if source.mean.iter().all(|&v| v >= 0.95) {
        return None;
    }
    if source.clipped != 0 {
        return Some(1.);
    }
    if source.mean.iter().any(|&v| v <= 0.) {
        return None;
    }
    let strongest = source.mean.into_iter().fold(0f32, f32::max);
    for (c, &v) in source.mean.iter().enumerate() {
        if v >= strongest.min(0.995) {
            source.clipped |= 1 << c;
        }
    }
    (strongest > START).then(|| smoothstep(START, 0.995, strongest))
}

impl super::Plan {
    /// Coordinates are local to the working head used to build this plan.
    #[inline]
    pub fn apply(&self, x: usize, y: usize, camera: Rgb) -> Rgb {
        self.apply_with_evidence(x, y, camera, None)
    }

    pub(in crate::render) fn apply_with_evidence(
        &self,
        x: usize,
        y: usize,
        camera: Rgb,
        evidence: Option<(Rgb, Rgb)>,
    ) -> Rgb {
        let fallback = || evidence.map_or(camera, |(wb, shoulder)| recover(camera, wb, shoulder));
        let row = &self.rows[(y + self.offset.1) / self.step];
        if row.is_empty() {
            return fallback();
        }
        let column = (x + self.offset.0) / self.step;
        let index = row.partition_point(|r| r.end <= column);
        let Some(run) = row.get(index).filter(|r| r.start <= column) else {
            return fallback();
        };
        run.fix
            .apply(camera, evidence.map(|(_, signal)| signal), fallback)
    }
    /// For offline comparisons on a private copy. Use Color and Luminance
    /// zero so subsequent NR cannot alter the reconstructed channel ratios.
    pub fn apply_to(&self, head: &mut super::WorkingImage) {
        use rayon::prelude::*;
        head.preview_filter = Default::default();
        head.cam
            .par_chunks_mut(head.width)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, camera) in row.iter_mut().enumerate() {
                    *camera = self.apply(x, y, *camera);
                }
            });
    }
}

impl Fix {
    pub(super) fn apply(
        self,
        camera: Rgb,
        progressive: Option<Rgb>,
        fallback: impl Fn() -> Rgb,
    ) -> Rgb {
        match self {
            Fix::Neutral(neutral) => neutral,
            Fix::Plateau { target, weight } => {
                let floor = fallback();
                std::array::from_fn(|i| floor[i] + weight * (target[i] - floor[i]))
            }
            Fix::Boundary { target, weight } => {
                let floor = fallback();
                if progressive.is_none() {
                    return floor;
                }
                let low = camera[0].min(camera[1]).min(camera[2]);
                let mix = weight * smoothstep(0., 0.05, 0.96 - low);
                std::array::from_fn(|i| floor[i] + mix * (target[i] - floor[i]))
            }
            Fix::Partial {
                reference,
                ratio,
                weight,
            } => {
                let proposal = std::array::from_fn(|c| {
                    if ratio[c] == 0. {
                        camera[c]
                    } else {
                        camera[c].max((camera[reference] * ratio[c]).min(4.))
                    }
                });
                if let Some(signal) = progressive {
                    let low = signal[0].min(signal[1]).min(signal[2]);
                    let confidence = weight * (1. - smoothstep(0.90, 0.95, low));
                    // Increasing donor strength must not lower a channel.
                    // Reserve a third of the neutral lift as a floor instead
                    // of switching from neutral to a weaker prediction.
                    let baseline = fallback();
                    std::array::from_fn(|i| {
                        let lift = baseline[i] - camera[i];
                        let bound = (camera[i] + lift / 3.).max(proposal[i]);
                        if confidence == 1. {
                            bound
                        } else {
                            baseline[i] + confidence * (bound - baseline[i])
                        }
                    })
                } else {
                    proposal
                }
            }
        }
    }
}

impl Sensor<'_> {
    // One dark red or blue site shifts the mean of eight measurements.
    // Confirm the same CFA phase one period away in all four directions.
    // This also protects genuine edges or lines crossing a white region.
    pub(super) fn plateau(&self, x: usize, y: usize, mean: Rgb) -> Option<Fix> {
        const PERIOD: usize = 6;
        let low = mean.into_iter().fold(1f32, f32::min);
        if low < 0.74
            || (self.pad == 0 && low >= 0.975)
            || self.block > 2 * PERIOD
            || mean.into_iter().filter(|v| *v > START).count() < 2
        {
            return None;
        }
        // A 1:1 head samples centered, overlapping cells. Check the union
        // of those footprints, always inside active sensor bounds.
        let (l, t, r, b) = self.bounds;
        let xs = x.saturating_sub(self.pad).max(l)..(x + self.block + self.pad).min(r);
        let ys = y.saturating_sub(self.pad).max(t)..(y + self.block + self.pad).min(b);
        let mut minimum = 1f32;
        let mut missing = 0;
        let mut darkness = 0f32;
        let mut total = [0.; 3];
        let mut count = [0.; 3];
        for j in ys {
            for i in xs.clone() {
                let v = self.frame.norm_at(i, j);
                if v > START {
                    let c = self.frame.plane_at(i, j);
                    minimum = minimum.min(v);
                    total[c] += v;
                    count[c] += 1.;
                    continue;
                }
                if v >= 0.2
                    || missing >= 2
                    || i < l + PERIOD
                    || j < t + PERIOD
                    || i + PERIOD >= r
                    || j + PERIOD >= b
                {
                    return None;
                }
                missing += 1;
                darkness = darkness.max(v);
                for (a, b) in [
                    (i - PERIOD, j),
                    (i + PERIOD, j),
                    (i, j - PERIOD),
                    (i, j + PERIOD),
                ] {
                    minimum = minimum.min(self.frame.norm_at(a, b));
                }
            }
        }
        if missing == 0 || minimum <= START || count.contains(&0.) {
            return None;
        }
        let level = (0..3)
            .map(|c| total[c] / count[c] / self.neutral[c])
            .fold(0f32, f32::max);
        Some(Fix::Plateau {
            target: self.neutral.map(|v| v * level),
            weight: smoothstep(START, 0.99, minimum) * (1. - smoothstep(0.05, 0.2, darkness)),
        })
    }

    // A demosaic footprint can straddle the masked margins of the active
    // area. Only support an edge when the entire inner CFA cell is bright.
    pub(super) fn edge_estimate(&self, x: usize, y: usize) -> Option<Fix> {
        const PERIOD: usize = 6;
        if self.block != PERIOD {
            return None;
        }
        let (l, t, r, b) = self.bounds;
        let near_margin = (l > 0 && x <= l + PERIOD)
            || (t > 0 && y <= t + PERIOD)
            || (r < self.frame.width && x + 2 * PERIOD >= r)
            || (b < self.frame.height && y + 2 * PERIOD >= b);
        if !near_margin || self.frame.cfa_period() != PERIOD || !self.contains(x, y) {
            return None;
        }
        let mut minimum = 1.0_f32;
        for j in y..y + PERIOD {
            for i in x..x + PERIOD {
                minimum = minimum.min(self.frame.norm_at(i, j));
                if minimum <= 0.96 {
                    return None;
                }
            }
        }
        let mean = self.sample(x, y).mean;
        let level = (0..3)
            .map(|i| mean[i] / self.neutral[i])
            .fold(0_f32, f32::max);
        Some(Fix::Boundary {
            target: self.neutral.map(|v| v * level),
            weight: smoothstep(0.96, 0.99, minimum),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::recover;
    #[test]
    fn untouched_signed_and_dark_channels() {
        let wb = [1.85, 1., 2.05];
        for c in [
            [-0.025, 1., 1.],
            [0.993, -0.05, 0.998],
            [1., 1., -0.004],
            [0.1, 0.998, 1.0],
            [0.0, 0.991, 0.994],
            [0.001, 0.22, 0.35],
        ] {
            assert_eq!(recover(c, wb, c), c);
        }
    }
}
