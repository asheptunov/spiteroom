//! Vibrance as Lightroom applies it, since V2.2 (#715).
//!
//! Saturation and value change by factors that depend on hue, saturation and value
//! in linear ProPhoto RGB. Hue stays as it is. Blues gain most, reds and dark
//! tones least. Colors that leave sRGB are clipped per channel.
//!
//! Fitted to exports of 8 photos at Vibrance -100, -50, 50 and 100. Each photo was
//! also predicted from the other seven.
use crate::calibration::MonotoneSpline;
use crate::color::{invert3, mat3_apply, WorkingSpace};
use std::sync::Arc;

const HUES: usize = 12;
const SATURATIONS: [f32; 8] = [0., 0.05, 0.12, 0.2, 0.32, 0.5, 0.72, 1.];
/// Value in stops from white.
const VALUES: [f32; 8] = [-9., -7., -5.5, -4., -2.7, -1.6, -0.7, 0.];

/// The logarithm of a change is the sum of one curve for each coordinate.
struct Fit {
    /// Every 30 degrees from red.
    hue: [f32; HUES],
    saturation: [f32; 8],
    value: [f32; 8],
}

/// Changes of saturation and value at one slider position.
type Position = [Fit; 2];

const PLUS_50: Position = [
    Fit {
        hue: [
            -3.17, -1.81, -0.98, -1.19, -1.04, -1.04, -1.01, -0.99, -1.11, -1.05, -1.17, -1.65,
        ],
        saturation: [-0.1, -0.07, 0.02, 0., -0.12, -0.36, -0.8, -1.26],
        value: [-0.99, -0.95, -0.35, 0.1, 0.11, 0., -0.01, -0.38],
    },
    Fit {
        hue: [
            -2.35, -2.32, -2.24, -2.02, -2.04, -2.04, -2.05, -2.05, -2.07, -2.11, -2.18, -2.27,
        ],
        saturation: [0.02, 0.02, 0.02, 0., -0.06, -0.17, -0.57, -0.71],
        value: [-0.21, -0.18, 0.02, 0.21, 0.23, 0., -0.19, -0.3],
    },
];
const PLUS_100: Position = [
    Fit {
        hue: [
            -1.46, -0.49, 0.17, -0.21, 0., 0., 0.06, 0.06, -0.09, -0.04, -0.13, -0.39,
        ],
        saturation: [-0.09, 0.03, 0.06, 0., -0.2, -0.54, -1.12, -3.01],
        value: [-1.37, -1.15, -0.46, 0.08, 0.07, 0., -0.14, -0.72],
    },
    Fit {
        hue: [
            -1.23, -1.22, -1.29, -0.98, -1.07, -1.1, -1.13, -1.14, -1.26, -1.15, -1.17, -1.2,
        ],
        saturation: [0.06, 0.06, 0.06, 0., -0.17, -0.33, -0.72, -1.29],
        value: [-0.52, -0.45, -0.03, 0.14, 0.24, 0., -0.26, -0.77],
    },
];
const MINUS_50: Position = [
    Fit {
        hue: [
            -0.37, -0.4, -0.44, -0.38, -0.46, -0.45, -0.44, -0.43, -0.41, -0.39, -0.41, -0.38,
        ],
        saturation: [0.06, 0.05, 0.03, 0., -0.08, -0.26, -0.55, -1.29],
        value: [0.28, 0.27, 0.21, 0.07, 0.06, 0., 0.02, 0.18],
    },
    Fit {
        hue: [
            -0.41, -0.41, -0.45, -0.3, -0.41, -0.42, -0.45, -0.47, -0.38, -0.42, -0.41, -0.41,
        ],
        saturation: [0.21, 0.21, 0.13, 0., -0.12, -0.31, -0.62, -1.33],
        value: [-0.61, -0.53, -0.2, 0.17, 0.18, 0., -0.43, -1.14],
    },
];
const MINUS_100: Position = [
    Fit {
        hue: [
            0.97, 0.93, 0.88, 0.95, 1.01, 0.95, 0.89, 0.83, 0.85, 0.95, 0.95, 0.99,
        ],
        saturation: [0.26, 0.26, 0.13, 0., -0.25, -0.53, -0.98, -1.67],
        value: [0.8, 0.72, 0.54, 0.14, 0.07, 0., -0.11, -0.05],
    },
    Fit {
        hue: [
            0.39, 0.39, 0.35, 0.51, 0.39, 0.35, 0.29, 0.24, 0.41, 0.37, 0.41, 0.38,
        ],
        saturation: [0.29, 0.27, 0.12, 0., -0.1, -0.26, -0.56, -1.55],
        value: [-0.97, -0.72, -0.28, 0.19, 0.15, 0., -0.44, -1.41],
    },
];

/// Cells along hue, the square root of saturation and the fourth root of value.
/// The roots spend cells on dull colors and shadows.
const H: usize = 36;
const S: usize = 25;
const V: usize = 25;

/// One fit sampled at the cells of each coordinate.
struct Sampled([Vec<f32>; 3]);

impl Sampled {
    fn new(fit: &Fit) -> Self {
        // Repeat two hues on each side, so the circle closes smoothly.
        let turn: Vec<f32> = (0..HUES + 5).map(|i| 30. * i as f32 - 60.).collect();
        let hue: Vec<f32> = (0..HUES + 5)
            .map(|i| fit.hue[(i + HUES - 2) % HUES])
            .collect();
        let hue = MonotoneSpline::new(&turn, &hue);
        let saturation = MonotoneSpline::new(&SATURATIONS, &fit.saturation);
        let value = MonotoneSpline::new(&VALUES, &fit.value);
        let at = |i: usize, n: usize| i as f32 / (n - 1) as f32;
        Self([
            (0..H)
                .map(|i| hue.eval(360. * i as f32 / H as f32))
                .collect(),
            (0..S).map(|i| saturation.eval(at(i, S).powi(2))).collect(),
            (0..V)
                .map(|i| value.eval(4. * at(i, V).max(1e-3).log2()))
                .collect(),
        ])
    }

    /// The size of the change, always positive.
    fn at(&self, [h, s, v]: [usize; 3]) -> f32 {
        (self.0[0][h] + self.0[1][s] + self.0[2][v]).exp()
    }
}

#[derive(PartialEq)]
pub(super) struct VibranceTable {
    /// Factors for saturation and value. Value varies fastest, then saturation.
    cells: Vec<[f32; 2]>,
    from_srgb: [[f32; 3]; 3],
}

impl VibranceTable {
    /// `vibrance` is the slider value. `None` at rest.
    pub(super) fn new(vibrance: f32) -> Option<Arc<Self>> {
        if vibrance == 0. {
            return None;
        }
        let [half, full] = if vibrance > 0. {
            [&PLUS_50, &PLUS_100]
        } else {
            [&MINUS_50, &MINUS_100]
        }
        .map(|position| [Sampled::new(&position[0]), Sampled::new(&position[1])]);
        let sign = vibrance.signum();
        let amount = (vibrance.abs() / 100.).min(1.);
        // Through no change at 0 and both fits. The limits keep every step of
        // the slider going the same way.
        let between = |half: f32, full: f32| {
            let half = (half / full).clamp(0.25, 0.75) * full;
            1. + amount * (4. * half - full + amount * 2. * (full - 2. * half))
        };
        let cells = (0..H * S * V).map(|i| {
            let at = [i / (S * V), i / V % S, i % V];
            // Grays have no color to change, and keep their value.
            let saturation = (at[1] as f32 / (S - 1) as f32).powi(2);
            let change = |c: usize, scale: f32| {
                let change = |fit: &Sampled| (sign * scale * fit.at(at)).exp() - 1.;
                between(change(&half[c]), change(&full[c]))
            };
            let value = if saturation > 0. {
                change(1, saturation)
            } else {
                1.
            };
            [change(0, 1.), value]
        });
        Some(Arc::new(Self {
            cells: cells.collect(),
            from_srgb: invert3(&WorkingSpace::LinearProPhoto.to_linear_srgb_matrix())
                .expect("fixed primaries"),
        }))
    }

    /// Factors between the eight nearest cells.
    #[inline]
    fn lookup(&self, hue: f32, saturation: f32, value: f32) -> [f32; 2] {
        let h = hue * (H as f32 / 6.);
        let s = saturation.sqrt() * (S - 1) as f32;
        let v = value.min(1.).sqrt().sqrt() * (V - 1) as f32;
        let (hi, si, vi) = (h as usize, (s as usize).min(S - 2), (v as usize).min(V - 2));
        let (hf, sf, vf) = (h - hi as f32, s - si as f32, v - vi as f32);
        let mix =
            |a: [f32; 2], b: [f32; 2], t: f32| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
        let row = |h: usize, s: usize| {
            let at = (h % H * S + s) * V + vi;
            mix(self.cells[at], self.cells[at + 1], vf)
        };
        let plane = |h: usize| mix(row(h, si), row(h, si + 1), sf);
        mix(plane(hi), plane(hi + 1), hf)
    }

    /// Linear sRGB in and out, within 0 to 1.
    #[inline]
    pub(super) fn apply(&self, srgb: [f32; 3]) -> [f32; 3] {
        let rgb = mat3_apply(&self.from_srgb, srgb).map(|v| v.max(0.));
        let [r, g, b] = rgb;
        let high = r.max(g).max(b);
        let span = high - r.min(g).min(b);
        // Grays, including the rounding error of their conversion.
        if span <= high * 1e-5 {
            return srgb;
        }
        let hue = if r == high {
            ((g - b) / span).rem_euclid(6.)
        } else if g == high {
            (b - r) / span + 2.
        } else {
            (r - g) / span + 4.
        };
        let saturation = span / high;
        let [more, brighter] = self.lookup(hue, saturation, high);
        let more = more.min(1. / saturation);
        let value = high * brighter;
        let changed = rgb.map(|v| value * (1. - (1. - v / high) * more));
        WorkingSpace::LinearProPhoto
            .to_linear_srgb(changed)
            .map(|v| v.clamp(0., 1.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMOUNTS: [f32; 8] = [-100., -75., -50., -10., 10., 50., 75., 100.];

    fn apply(vibrance: f32, rgb: [f32; 3]) -> [f32; 3] {
        VibranceTable::new(vibrance).unwrap().apply(rgb)
    }

    fn chroma(rgb: [f32; 3]) -> f32 {
        let [_, a, b] = crate::color::linear_srgb_to_lab(rgb);
        a.hypot(b)
    }

    #[test]
    fn grays_black_and_white_stay_exactly_the_same() {
        assert!(VibranceTable::new(0.).is_none());
        for vibrance in AMOUNTS {
            let table = VibranceTable::new(vibrance).unwrap();
            for i in 0..=255 {
                let gray = [crate::color::srgb_linearize(i as f32 / 255.); 3];
                assert_eq!(table.apply(gray), gray, "{vibrance} {i}");
            }
        }
    }

    #[test]
    fn color_grows_with_the_slider() {
        for rgb in [
            [0.05, 0.1, 0.3],
            [0.2, 0.1, 0.05],
            [0.04, 0.09, 0.03],
            [0.004, 0.003, 0.005],
        ] {
            let mut last = 0.;
            for vibrance in (-20..=20).filter(|v| *v != 0).map(|v| v as f32 * 5.) {
                let now = chroma(apply(vibrance, rgb));
                assert!(now > last, "{rgb:?} {vibrance}: {last} -> {now}");
                last = now;
            }
        }
    }

    #[test]
    fn blues_gain_more_than_skin_and_more_than_dark_blues() {
        let gain = |rgb| chroma(apply(100., rgb)) / chroma(rgb);
        let blue = gain([0.15, 0.2, 0.3]);
        assert!(blue > 1.5);
        assert!(blue > 1.2 * gain([0.4, 0.25, 0.18]));
        assert!(blue > 1.2 * gain([0.15, 0.2, 0.3].map(|v| v * 0.01)));
    }

    #[test]
    fn hue_stays_the_same_inside_srgb() {
        let to_wide = invert3(&WorkingSpace::LinearProPhoto.to_linear_srgb_matrix()).unwrap();
        // Where the middle channel sits between the others sets the hue.
        let middle = |rgb: [f32; 3]| {
            let mut v = mat3_apply(&to_wide, rgb);
            v.sort_by(f32::total_cmp);
            (v[1] - v[0]) / (v[2] - v[0])
        };
        for rgb in [[0.25, 0.28, 0.3], [0.3, 0.27, 0.25], [0.25, 0.28, 0.24]] {
            for vibrance in AMOUNTS {
                let out = apply(vibrance, rgb);
                assert!(out.iter().all(|v| *v > 0. && *v < 1.));
                assert!((middle(out) - middle(rgb)).abs() < 1e-3);
            }
        }
    }

    /// One 8-bit step in, no visible jump out, across cells and around the hue circle.
    #[test]
    fn neighboring_colors_stay_neighbors() {
        let linear = crate::color::srgb_linearize;
        for vibrance in AMOUNTS {
            let table = VibranceTable::new(vibrance).unwrap();
            let show = |rgb: [f32; 3]| table.apply(rgb.map(linear)).map(crate::color::srgb_gamma);
            for (saturation, value) in [(0.02, 0.5), (0.3, 0.2), (0.6, 0.8), (1., 0.9)] {
                let mut last = show(crate::color::hsv_to_rgb(0., saturation, value));
                for i in 1..=1440 {
                    let now = show(crate::color::hsv_to_rgb(i as f32 / 4., saturation, value));
                    for (a, b) in last.iter().zip(now) {
                        assert!((a - b).abs() < 0.03, "{vibrance} {saturation} {i}");
                    }
                    last = now;
                }
            }
        }
    }
}
