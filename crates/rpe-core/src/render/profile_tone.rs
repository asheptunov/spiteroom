//! Hue-preserving alternative to the per-channel Camera tone curve.
use super::{MonotoneSpline, TONE_LUT_SIZE};

type Table = [f32; TONE_LUT_SIZE];

pub(super) struct HueCurve {
    base: Box<Table>,
    sliders: Option<Box<Sliders>>,
}

struct Sliders {
    combined: Table,
    user: Table,
}

impl HueCurve {
    pub(super) fn new(spline: &MonotoneSpline) -> Self {
        let base = Box::new(std::array::from_fn(|i| {
            spline
                .eval(i as f32 / (TONE_LUT_SIZE - 1) as f32)
                .clamp(0., 1.)
        }));
        Self {
            base,
            sliders: None,
        }
    }

    /// Compose slider curves at the original sample positions so neutral
    /// pixels and the two extrema incur no second rounding step.
    pub(super) fn compose(&mut self, adjust: impl Fn(f32) -> f32) {
        self.sliders = Some(Box::new(Sliders {
            combined: std::array::from_fn(|i| adjust(self.base[i])),
            user: std::array::from_fn(|i| adjust(i as f32 / (TONE_LUT_SIZE - 1) as f32)),
        }));
    }

    #[inline]
    pub(super) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let [r, g, b] = rgb;
        let low = r.min(g).min(b);
        let high = r.max(g).max(b);
        let index = |v: f32| (v * (TONE_LUT_SIZE - 1) as f32 + 0.5) as usize;
        let i = index(low);
        let j = index(high);
        let from = self.base[i];
        let to = self.base[j];
        if i == j {
            return [self.sliders.as_ref().map_or(from, |s| s.combined[i]); 3];
        }
        // In display RGB, hue depends on the middle channel's relative
        // position. A nonlinear curve on each channel shifts that position.
        let middle = |v| from + (v - low) / (high - low) * (to - from);
        let Some(s) = &self.sliders else {
            // Reconstructing the maximum as from + (to - from) can
            // change the last bit and cross a 16-bit rounding boundary.
            return rgb.map(|v| if v == high { to } else { middle(v) });
        };
        rgb.map(|v| {
            if v == low {
                return s.combined[i];
            }
            if v == high {
                return s.combined[j];
            }
            // Interpolate only the middle channel, after Camera tone.
            let t = middle(v) * (TONE_LUT_SIZE - 1) as f32;
            let k = (t as usize).min(TONE_LUT_SIZE - 2);
            s.user[k] + (t - k as f32) * (s.user[k + 1] - s.user[k])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::{Calibration, BASE_CURVE_XS};

    #[test]
    fn user_sliders_keep_the_same_neutrals_and_extrema() {
        let calib = Calibration::default();
        let spline = MonotoneSpline::new(&BASE_CURVE_XS, &calib.base_curve);
        let mut curve = HueCurve::new(&spline);
        let sliders =
            super::super::ToneCurve::from_sliders([0., 0., 0., 100., 0.], &calib).unwrap();
        curve.compose(|v| sliders.apply(v));
        for i in 0..TONE_LUT_SIZE {
            let x = i as f32 / (TONE_LUT_SIZE - 1) as f32;
            let expected = sliders.apply(spline.eval(x));
            assert_eq!(curve.apply([x; 3]), [expected; 3]);
            let rgb = curve.apply([x, x * 0.5, 0.]);
            assert_eq!(rgb[0], expected);
            assert_eq!(rgb[2], 0.);
            let middle = sliders.apply(0.5 * spline.eval(x));
            assert!((rgb[1] - middle).abs() < 2e-6);
        }
    }

    #[test]
    fn camera_tone_preserves_hue_in_all_six_sectors_and_keeps_the_endpoints() {
        let spline = MonotoneSpline::new(&BASE_CURVE_XS, &Calibration::default().base_curve);
        let curve = HueCurve::new(&spline);
        for [lo, hi] in [
            [0., 1.],
            [0.1, 0.3],
            [0.46, 0.94],
            [0.8, 0.99],
            [476. / 1023., 1014. / 1023.],
        ] {
            let mapped = |v: f32| {
                let n = (TONE_LUT_SIZE - 1) as f32;
                spline.eval((v * n).round() / n)
            };
            assert_eq!(curve.apply([lo; 3]), [mapped(lo); 3]);
            for n in 0..=100 {
                let t = n as f32 / 100.;
                let middle = lo + t * (hi - lo);
                let values = [lo, middle, hi];
                let expected = [
                    mapped(lo),
                    mapped(lo) + t * (mapped(hi) - mapped(lo)),
                    mapped(hi),
                ];
                for order in [
                    [0, 1, 2],
                    [1, 0, 2],
                    [0, 2, 1],
                    [1, 2, 0],
                    [2, 0, 1],
                    [2, 1, 0],
                ] {
                    let rgb = curve.apply(order.map(|i| values[i]));
                    for (v, i) in rgb.into_iter().zip(order) {
                        if i == 1 {
                            assert!((v - expected[i]).abs() < 2e-6);
                        } else {
                            assert_eq!(v, expected[i]);
                        }
                    }
                }
            }
        }
        let sample = [0.94, 0.7, 0.46];
        let [r, g, b] = sample.map(|v| spline.eval(v));
        assert!(60. * (g - b) / (r - b) > 36.);
        let [r, g, b] = curve.apply(sample);
        assert!((60. * (g - b) / (r - b) - 30.).abs() < 1e-4);
    }
}
