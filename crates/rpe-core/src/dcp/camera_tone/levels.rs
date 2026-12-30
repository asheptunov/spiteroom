//! Positive global Whites and Blacks for V2.2 Camera tone.
//! Work in linear ProPhoto after subtracting the sensor black point.
//! Gains are sampled on the same grid as the camera curve.
use super::{position, SIZE, TOP};

#[derive(Default)]
pub(super) struct Levels {
    whites: Option<Vec<f32>>,
    blacks: Option<Vec<f32>>,
}

// The fits at half and full travel are in stops. Clamp the midpoint to the
// endpoint for very bright scenes so dragging farther cannot undo a lift.
fn lift(amount: f32, half: f32, full: f32) -> f32 {
    let t = (amount / 50.).clamp(0., 2.);
    let full = full.clamp(0., 6.);
    let half = half.clamp(0., full);
    if t <= 1. {
        half * t
    } else {
        half + (t - 1.) * (full - half)
    }
}

fn table(amount: f32, stops: impl Fn(f32) -> (f32, f32)) -> Option<Vec<f32>> {
    (amount > 0.).then(|| {
        (0..SIZE)
            .map(|i| {
                let light = (TOP * i as f32 / (SIZE - 1) as f32).powi(4);
                let (half, full) = stops(light.max(1. / 4096.).log2());
                lift(amount, half, full).exp2()
            })
            .collect()
    })
}

#[inline]
fn gain(curve: &[f32], light: f32) -> f32 {
    let (i, t) = position(light);
    curve[i] + t * (curve[i + 1] - curve[i])
}

impl Levels {
    pub(super) fn new(whites: f32, blacks: f32, bright: f32, spread: f32) -> Self {
        // At full Whites a dark scene needs more lift to reach white.
        // The soft knee leaves near-black values nearly unchanged.
        let z = bright.clamp(-4., 0.85);
        // The +75 response is lower than a straight interpolation in stops.
        // Fade this bend out on flat scenes. When highlights are sparse, the
        // upper end needs more lift instead, except near sensor saturation.
        let upper = ((whites - 50.) / 50.).clamp(0., 1.);
        let range = ((spread - 0.4) / 0.6).clamp(0., 1.);
        let sparse = ((spread - 1.7) / 0.5).clamp(0., 1.) * ((0.5 - bright) / 0.6).clamp(0., 1.);
        let extra = 0.2 * upper * sparse;
        // In mixed edits, proportional stops at +15 and +30 raised
        // midtones too far. Ease into the measured half-travel gain.
        let travel = if whites > 0. && whites < 50. {
            whites * whites / 50.
        } else if whites > 50. {
            whites - 22. * upper * (1. - upper) * range * (1. - 0.6 * upper * sparse)
        } else {
            whites
        };
        let whites = table(travel, |y| {
            let knee = |x: f32, k: f32| (k * x).exp().ln_1p() / k;
            // Leave shadows four stops below the white point alone.
            let boost = extra * ((y - z + 4.) / 2.).clamp(0., 1.);
            (
                knee(0.5744 + 0.0219 * z + 0.4163 * (y - z), 1.835),
                knee(boost + 1.7263 - 0.9215 * z + 0.4456 * (y - z), 1.1354),
            )
        });
        // Raise dark tones together to preserve their channel ratios.
        let blacks = table(blacks, |y| {
            (
                -0.0146 - 0.0678 * y + 0.004 * y * y,
                -0.1424 * y + 0.0066 * y * y,
            )
        });
        Self { whites, blacks }
    }

    #[inline]
    pub(super) fn apply(&self, mut rgb: [f32; 3]) -> [f32; 3] {
        if let Some(curve) = &self.blacks {
            let y = 0.288 * rgb[0] + 0.7119 * rgb[1] + 0.0001 * rgb[2];
            let scale = gain(curve, y);
            rgb = rgb.map(|v| v * scale);
        }
        if let Some(curve) = &self.whites {
            rgb = rgb.map(|v| v * gain(curve, v));
        }
        rgb
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_controls_are_exact_and_black_stays_black() {
        let pixel = [0., 0.05, 2.5];
        for amount in [0., -50., -100.] {
            let levels = Levels::new(amount, amount, -3., 0.);
            assert_eq!(levels.apply(pixel), pixel);
            assert!(levels.whites.is_none() && levels.blacks.is_none());
        }
        assert_eq!(Levels::new(100., 100., -4., 0.).apply([0.; 3]), [0.; 3]);
    }

    #[test]
    fn whites_reach_further_on_a_dark_photo_and_blacks_keep_channel_ratios() {
        let pixel = [0.025, 0.05, 0.1];
        let dark = Levels::new(100., 0., -3., 0.).apply(pixel);
        let bright = Levels::new(100., 0., 0., 0.).apply(pixel);
        assert!(dark[2] > 3. * bright[2] && bright[2] > pixel[2]);
        let lift = Levels::new(0., 100., 0., 0.).apply(pixel);
        assert!(lift[0] > pixel[0]);
        assert_eq!(lift[0] * 4., lift[2]);
        assert_eq!(Levels::new(0., 100., 0., 0.).apply([2.; 3]), [2.; 3]);
    }

    #[test]
    fn modest_whites_edits_ease_in_below_half_travel() {
        let stops = |v| (Levels::new(v, 0., -1., 0.).apply([0.25; 3])[0] * 4.).log2();
        assert!((stops(30.) / stops(50.) - 0.36).abs() < 0.001);
        assert!(stops(100.) > stops(50.));
    }

    #[test]
    fn upper_whites_ease_in_and_reach_further_only_for_sparse_highlights() {
        let render = |amount, spread, peak| {
            Levels::new(amount, 0., peak, spread).apply([0.005, 0.125, 0.25])
        };
        for amount in [15., 30., 50.] {
            assert_eq!(render(amount, 0., -1.), render(amount, 3., -1.));
        }
        assert!(render(75., 1., -1.)[1] < render(75., 0., -1.)[1]);
        let flat = render(100., 0., -1.);
        assert_eq!(flat, render(100., 1., -1.));
        let sparse = render(100., 3., -1.);
        assert_eq!(flat[0], sparse[0]);
        assert!(sparse[1] > flat[1]);
        assert_eq!(render(100., 3., 0.5), render(100., 0., 0.5));
    }

    #[test]
    fn sliders_preserve_tone_order_and_never_reverse_a_drag() {
        for (peak, spread) in [
            (-6., 0.),
            (-1., 0.),
            (-1., 1.),
            (-1., 3.),
            (0.2, 2.),
            (0.85, 3.),
            (4., 0.),
        ] {
            for pair in [[1., 0.], [0., 1.], [1., 1.]] {
                let mut previous = [0.; 256];
                for amount in [0., 10., 25., 49., 50., 51., 60., 75., 90., 95., 99., 100.] {
                    let levels = Levels::new(amount * pair[0], amount * pair[1], peak, spread);
                    let mut last = 0.;
                    for (i, old) in previous.iter_mut().enumerate() {
                        let v = (i as f32 / 128.).powi(4);
                        let [r, g, b] = levels.apply([v; 3]);
                        assert_eq!([r, r], [g, b]);
                        assert!(r.is_finite() && r >= last && r >= *old && r >= v);
                        *old = r;
                        last = r;
                    }
                }
            }
        }
    }
}
