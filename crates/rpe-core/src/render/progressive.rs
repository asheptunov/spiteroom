//! Continuous fallback for X-Trans camera channels around sensor white.
use super::super::smoothstep;
use super::{Fix, Rgb, Sensor};

// As a measurement approaches white it becomes a lower bound. Relax
// that bound smoothly toward the highest balanced channel. The weakest
// remaining bound limits all lifts, so a real dark color or a signed
// sample keeps its hue. Never lower a channel, or infer above the same
// 4x ceiling as the ratio-based donor repair.
pub(super) fn recover(camera: Rgb, wb: Rgb) -> Rgb {
    if camera[0].max(camera[1]).max(camera[2]) <= 0.91 {
        return camera;
    }
    let balanced = [camera[0] * wb[0], camera[1] * wb[1], camera[2] * wb[2]];
    let peak = balanced[0].max(balanced[1]).max(balanced[2]);
    let mut floor = peak;
    for i in 0..3 {
        let t = smoothstep(0.91, 0.99, camera[i]);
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
            assert_eq!(recover(c, wb), c);
        }
    }
}
