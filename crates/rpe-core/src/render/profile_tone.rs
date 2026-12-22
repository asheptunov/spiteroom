//! Hue-preserving alternative to the per-channel Camera tone curve.
use super::{MonotoneSpline, TONE_LUT_SIZE};

pub(super) struct HueCurve(Box<[f32; TONE_LUT_SIZE]>);

impl HueCurve {
    pub(super) fn new(spline: &MonotoneSpline) -> Self {
        Self(Box::new(std::array::from_fn(|i| {
            spline
                .eval(i as f32 / (TONE_LUT_SIZE - 1) as f32)
                .clamp(0., 1.)
        })))
    }

    #[inline]
    pub(super) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let [r, g, b] = rgb;
        let low = r.min(g).min(b);
        let high = r.max(g).max(b);
        let map = |v: f32| self.0[(v * (TONE_LUT_SIZE - 1) as f32 + 0.5) as usize];
        let from = map(low);
        if low == high {
            return [from; 3];
        }
        let to = map(high);
        // In display RGB, hue depends on the middle channel's relative
        // position. A nonlinear curve on each channel shifts that position.
        rgb.map(|v| from + (v - low) / (high - low) * (to - from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::{Calibration, BASE_CURVE_XS};

    #[test]
    fn camera_tone_preserves_hue_in_all_six_sectors_and_keeps_the_endpoints() {
        let spline = MonotoneSpline::new(&BASE_CURVE_XS, &Calibration::default().base_curve);
        let curve = HueCurve::new(&spline);
        for [lo, hi] in [[0., 1.], [0.1, 0.3], [0.46, 0.94], [0.8, 0.99]] {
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
                        assert!((v - expected[i]).abs() < 2e-6);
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
