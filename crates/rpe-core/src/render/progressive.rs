//! Continuous fallback for X-Trans camera channels around sensor white.
use super::super::smoothstep;
use super::{Fix, Rgb, Sensor};

// As a measurement approaches white it becomes a lower bound. Relax
// that bound smoothly toward the highest balanced channel. The weakest
// remaining bound limits all lifts, so a real dark color or a signed
// sample keeps its hue. Never lower a channel, or infer above the same
// 4x ceiling as the ratio-based donor repair.
pub(super) fn recover(camera: Rgb, wb: Rgb, shoulder: Rgb) -> Rgb {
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

impl Fix {
    pub(super) fn apply(self, camera: Rgb, progressive: bool, fallback: impl Fn() -> Rgb) -> Rgb {
        match self {
            Fix::Neutral(neutral) => neutral,
            Fix::Boundary { target, weight } => {
                let floor = fallback();
                if !progressive {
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
                if progressive {
                    let low = camera[0].min(camera[1]).min(camera[2]);
                    // A donor can predict only a tiny lift while the other
                    // channels imply substantial clipping. Don't let a
                    // single such match cancel the neutral estimate. Keep
                    // well-supported donors and all earlier edits exact.
                    let support = weight * (1. - smoothstep(0.90, 0.95, low));
                    let baseline = fallback();
                    std::array::from_fn(|i| {
                        let lift = baseline[i] - camera[i];
                        let strength = if lift > 0.0 {
                            smoothstep(0.15, 1. / 3., (proposal[i] - camera[i]) / lift)
                        } else {
                            1.
                        };
                        let confidence = support * strength;
                        if confidence == 1. {
                            proposal[i]
                        } else {
                            baseline[i] + confidence * (proposal[i] - baseline[i])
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
