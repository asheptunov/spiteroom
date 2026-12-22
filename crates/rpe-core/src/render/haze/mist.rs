//! Scene brightness for Adaptive Dehaze. Both endpoints come from the same
//! whole-frame samples at every zoom level, even for a local adjustment.

#[derive(Clone, Copy)]
pub(super) struct Mist {
    light: f32,
    sky: f32,
    pub(super) removal: Option<super::removal::Removal>,
}

impl Mist {
    pub(super) fn fit(mut values: Vec<f32>, clearing: bool) -> Self {
        values.sort_unstable_by(f32::total_cmp);
        let mean = |a, b| {
            let index = |percent: usize| (values.len() - 1) * percent / 100;
            let band = &values[index(a)..=index(b)];
            band.iter().sum::<f32>() / band.len() as f32
        };
        // Average percentile bands so one changing sample can't switch the
        // anchor. A bright background should not wash out a dark foreground.
        let sky = mean(98, 100).clamp(0.25, 1.);
        let light = mean(70, 80).min(1.75 * mean(45, 55)).clamp(0.16, sky);
        let removal =
            clearing.then(|| super::removal::Removal::fit(mean(2, 6), mean(45, 55), mean(98, 100)));
        Self {
            light,
            sky,
            removal,
        }
    }

    /// Return target display luma and the common gain for chroma.
    #[inline]
    pub(super) fn adjust(
        self,
        amount: f32,
        y: f32,
        peak: f32,
        prior: f32,
        gain: f32,
    ) -> (f32, f32) {
        let u = (y / self.sky).clamp(0., 1.);
        // The most negative slope is -a(3-a)/2 times light/sky. Both
        // factors are at most one. Limit lift near white to leave contrast.
        let lift = 0.5 * amount * self.light * (1. - u) * (1. + (2. - amount) * u);
        let cap = amount * (1. - y) * 0.68 * (1. + 0.25 * amount);
        let target = y + lift.min(cap);
        if target <= prior {
            return (target, gain);
        }

        // Leave half a display code before rounding to white. Ease the
        // extra lift to zero as the old response reaches that threshold.
        const LIMIT: f32 = 1. - 0.51 / 255.;
        let room = (LIMIT - prior).max(0.);
        let target = target.min(prior + room * room / (room + (1. - LIMIT)));
        let span = peak - y;
        if target > prior && gain * span > LIMIT - target {
            // When a channel was already white, preserve its relative
            // excursion. Clamping only the largest channel can turn a
            // second channel white and cause a hue jump at the boundary.
            let old_gain = gain.min((1. - prior) / span);
            let available = LIMIT - target;
            let bound = (available / span).max(old_gain * (available / room));
            return (target, gain.min(bound));
        }
        (target, gain)
    }
}
