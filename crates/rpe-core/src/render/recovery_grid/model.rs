use super::{smoothstep, Rgb, SHOULDER};

/// With no remaining measurement, white balance is the only neutral
/// reference. Scale the transition width in sensor codes and cap it
/// on low-precision sensors.
#[derive(Debug)]
pub(super) struct Neutral {
    width: f32,
    coarse: f32,
    lift: Rgb,
}

impl Neutral {
    pub(super) fn new(wb: Rgb, quantum: f32) -> Self {
        let peak = wb.into_iter().fold(0., f32::max);
        Self {
            width: (128. * quantum).clamp(SHOULDER, 0.125),
            coarse: smoothstep(1. / 2048., 1. / 1024., quantum),
            lift: wb.map(|gain| ((peak / gain).min(4.) - 1.).max(0.)),
        }
    }

    #[inline]
    pub(super) fn recover(&self, camera: Rgb, plateau: Option<Rgb>) -> Rgb {
        if self.coarse == 0. {
            if let Some(neutral) = plateau {
                return neutral;
            }
        }
        let low = camera.into_iter().fold(f32::INFINITY, f32::min);
        let t = ((low - (1. - self.width)) / self.width).clamp(0., 1.);
        let weight = t * (0.5 + 0.5 * t);
        let neutral =
            plateau.unwrap_or_else(|| std::array::from_fn(|i| camera[i] + weight * self.lift[i]));
        if self.coarse == 0. {
            return neutral;
        }

        // A short shoulder can amplify a single step on a low-precision
        // sensor into a visible hue jump after sharpening. Approach white
        // over a wider interval. Blend quadratic and quartic curves to
        // limit early lift while keeping the approach to white smooth.
        // Require a near-white peak so lower values are left alone.
        const WIDTH: f32 = 5. / 16.;
        let t = ((low - (1. - WIDTH)) / WIDTH).clamp(0., 1.);
        let peak = camera.into_iter().fold(0., f32::max);
        let gain = t * t * (0.5 + 0.5 * t * t) * smoothstep(0.875, 0.99, peak);
        std::array::from_fn(|i| {
            let wide = camera[i] + gain * self.lift[i];
            neutral[i] + self.coarse * (wide - neutral[i])
        })
    }
}

/// Neighbor color (normalized to a common exposure) and the maximum
/// justifiable increase in each channel, both in linear camera units.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Estimate {
    pub(super) color: Rgb,
    pub(super) lift: Rgb,
}

impl Estimate {
    /// Fit the brightness of the neighbor color to the measured channels.
    /// As the last channel saturates, the fit loses rank. Each clipped
    /// measurement then gives a lower bound on brightness. Blend into the
    /// least brightness satisfying all three bounds before the fit vanishes.
    fn predict(&self, camera: Rgb) -> Rgb {
        let mut sum = 0.;
        let mut norm = 0.;
        let mut lower = 0f32;
        for (color, sample) in self.color.into_iter().zip(camera) {
            let weight = 1. - smoothstep(0.73, 0.98, sample);
            sum += color * weight * sample;
            norm += color * weight * color;
            lower = lower.max(sample.min(1.) / color.max(0.01));
        }
        let fit = sum / norm.max(1e-5);
        let brightness = lower + smoothstep(0.005, 0.028, norm) * (fit - lower);
        self.color.map(|v| v * brightness)
    }

    pub(super) fn recover(&self, camera: Rgb, base: Rgb) -> Rgb {
        let support = self.lift.into_iter().fold(0., f32::max);
        if support == 0. {
            return base;
        }
        let predicted = self.predict(camera);
        // Compare in sensor space, where values above white are censored.
        // A large residual suggests an unrelated hue across a boundary.
        let residual = predicted
            .into_iter()
            .zip(camera)
            .map(|(p, s)| (p.min(1.) - s).abs() / (0.15 + s.abs()))
            .fold(0., f32::max);
        let agreement = 1. - smoothstep(0.04, 0.18, residual);
        let peak = predicted.into_iter().fold(0., f32::max);
        let limit = 1. - smoothstep(2.1, 3., peak);
        let measured = camera.into_iter().fold(0., f32::max);
        let trust = support * agreement * limit * smoothstep(0.875, 0.955, measured);
        std::array::from_fn(|i| {
            let value = camera[i];
            // A strongly supported color can inform a second channel only
            // when that measurement is itself approaching sensor white.
            let bound = self.lift[i].max(support * smoothstep(0.955, 0.998, value));
            let correction =
                (predicted[i] - value).max(0.) * smoothstep(0.9, 0.998, value) * agreement * limit;
            value + bound.min(correction).max((1. - trust) * (base[i] - value))
        })
    }
}
