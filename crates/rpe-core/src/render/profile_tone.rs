//! Hue-preserving alternative to the per-channel Camera tone curve.
use super::{MonotoneSpline, TONE_LUT_SIZE};

type Table = [f32; TONE_LUT_SIZE];

pub(super) struct HueCurve {
    base: Box<Table>,
    /// Lower-convex-hull tangent anchor `u*(j)` maximizing the chord slope
    /// `(base[j] - base[u]) / (j - u)` over `0 <= u < j`. Clamping the lower
    /// chord endpoint to `>= u*(j)` keeps the highlight shoulder's exact hue
    /// preservation while preventing the shadow toe's convex bend from turning
    /// a dropping minimum channel into a brightness-reversal ridge (#632).
    tangent: Box<[u16; TONE_LUT_SIZE]>,
    sliders: Option<Box<Sliders>>,
}

struct Sliders {
    combined: Table,
    user: Table,
}

fn lower_hull_tangents(base: &Table) -> Box<[u16; TONE_LUT_SIZE]> {
    let mut tangent = Box::new([0u16; TONE_LUT_SIZE]);
    let mut hull = Vec::with_capacity(64);
    hull.push(0usize);
    let slope = |u: usize, j: usize| (f64::from(base[j]) - f64::from(base[u])) / (j - u) as f64;
    for j in 1..TONE_LUT_SIZE {
        let mut lo = 0usize;
        let mut hi = hull.len() - 1;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if slope(hull[mid + 1], j) > slope(hull[mid], j) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        tangent[j] = hull[lo] as u16;
        while hull.len() >= 2 {
            let a = hull[hull.len() - 2];
            let b = hull[hull.len() - 1];
            let lhs = (f64::from(base[b]) - f64::from(base[a])) * (j - b) as f64;
            let rhs = (f64::from(base[j]) - f64::from(base[b])) * (b - a) as f64;
            if lhs >= rhs {
                hull.pop();
            } else {
                break;
            }
        }
        hull.push(j);
    }
    tangent
}

impl HueCurve {
    pub(super) fn new(spline: &MonotoneSpline) -> Self {
        let base = Box::new(std::array::from_fn(|i| {
            spline
                .eval(i as f32 / (TONE_LUT_SIZE - 1) as f32)
                .clamp(0., 1.)
        }));
        let tangent = lower_hull_tangents(&base);
        Self {
            base,
            tangent,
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
        let scale = (TONE_LUT_SIZE - 1) as f32;
        let index = |v: f32| (v * scale + 0.5) as usize;
        let i = index(low);
        let j = index(high);
        let from = self.base[i];
        let to = self.base[j];
        if i == j {
            return [self.sliders.as_ref().map_or(from, |s| s.combined[i]); 3];
        }
        let anchor = self.tangent[j] as usize;
        // In display RGB, hue depends on the middle channel's relative
        // position. Above the shadow tangent `anchor`, interpolate along the
        // full `[low, high]` chord; when `low < anchor`, clamp the chord
        // start to `anchor` (and keep `v <= anchor` on the base curve) so
        // dropping `low` into a convex shadow toe cannot lift the middle
        // channel into a bright ridge.
        let middle = |v: f32| -> (Option<usize>, f32) {
            if i >= anchor {
                (None, from + (v - low) / (high - low) * (to - from))
            } else {
                let k = index(v);
                if k <= anchor {
                    (Some(k), self.base[k])
                } else {
                    let u = anchor as f32 / scale;
                    let fu = self.base[anchor];
                    let m = fu + (v - u) / (high - u) * (to - fu);
                    (None, m.clamp(from, to))
                }
            }
        };
        let Some(s) = &self.sliders else {
            // Reconstructing the extrema from the chord can change the last
            // bit and cross a 16-bit rounding boundary.
            return rgb.map(|v| {
                if v == low {
                    from
                } else if v == high {
                    to
                } else {
                    middle(v).1
                }
            });
        };
        rgb.map(|v| {
            if v == low {
                return s.combined[i];
            }
            if v == high {
                return s.combined[j];
            }
            match middle(v) {
                (Some(k), _) => s.combined[k],
                (None, m) => {
                    // Interpolate only the middle channel, after Camera tone.
                    let t = m * scale;
                    let k = (t as usize).min(TONE_LUT_SIZE - 2);
                    s.user[k] + (t - k as f32) * (s.user[k + 1] - s.user[k])
                }
            }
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
            assert!(rgb[1] >= 0. && rgb[1] <= expected + 1e-6);
            // Above the shadow tangent, the middle channel follows the exact
            // hue-preserving chord composed through the user slider curve.
            let lo = 0.46 * x;
            let mid = 0.70 * x;
            let hi = 0.94 * x;
            let j = (hi * (TONE_LUT_SIZE - 1) as f32 + 0.5) as usize;
            let i_lo = (lo * (TONE_LUT_SIZE - 1) as f32 + 0.5) as usize;
            if i_lo >= curve.tangent[j] as usize && j > i_lo {
                let s_rgb = curve.apply([hi, mid, lo]);
                let chord =
                    curve.base[i_lo] + (mid - lo) / (hi - lo) * (curve.base[j] - curve.base[i_lo]);
                let expected_mid = sliders.apply(chord);
                assert!((s_rgb[1] - expected_mid).abs() < 2e-5);
            }
        }
    }

    #[test]
    fn camera_tone_preserves_hue_in_all_six_sectors_and_keeps_the_endpoints() {
        let spline = MonotoneSpline::new(&BASE_CURVE_XS, &Calibration::default().base_curve);
        let curve = HueCurve::new(&spline);
        // Above the shadow toe tangent, every sector keeps exact hue-preserving chords.
        for [lo, hi] in [[0.46, 0.94], [0.8, 0.99], [476. / 1023., 1014. / 1023.]] {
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

    #[test]
    fn shadow_blue_ramp_has_no_brightness_reversal_ridge() {
        let spline = MonotoneSpline::new(&BASE_CURVE_XS, &Calibration::default().base_curve);
        let curve = HueCurve::new(&spline);
        // Deep saturated blue ramp (`r` dropping from `g` to `0`, #632):
        // the middle channel `g` must never brighten as `r` decreases.
        let g = 167. / 1023.;
        let b = 541. / 1023.;
        let mut prev_g = curve.apply([0., g, b])[1];
        for r_step in 1..=167 {
            let r = r_step as f32 / 1023.;
            let out = curve.apply([r, g, b]);
            assert!(out[0] <= out[1] && out[1] <= out[2]);
            assert!(
                out[1] >= prev_g - 1e-6,
                "reversal at r={r_step}: {} < {prev_g}",
                out[1]
            );
            prev_g = out[1];
        }
    }
}
