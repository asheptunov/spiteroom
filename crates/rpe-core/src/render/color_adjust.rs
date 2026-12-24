//! Linear-light Saturation and Vibrance for V2 SDR edits (#496).
//! Scaling chroma around linear Rec.709 luminance avoids the dark/bright
//! lightness shifts caused by gamma-space luma interpolation, while keeping
//! channel ordering, exact gray at Saturation -100, and smooth gamut-safe
//! roll-off near full saturation and warm skin hues.
use crate::color;
use crate::render::smoothstep;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LinearColor {
    sat_factor: f32,
    vibrance: f32,
    smooth: bool,
}

impl LinearColor {
    pub(super) fn new(saturation: f32, vibrance: f32, smooth: bool) -> Option<Self> {
        if saturation == 0.0 && vibrance == 0.0 {
            return None;
        }
        Some(Self {
            sat_factor: (1.0 + saturation / 100.0).max(0.0),
            vibrance,
            smooth,
        })
    }

    /// C1-continuous warm orange/skin weight in [0, 1], vanishing smoothly
    /// with zero derivative at both red (0°) and yellow (60°) sector edges.
    #[inline]
    fn skin_weight([r, g, b]: [f32; 3]) -> f32 {
        if r > g && g > b {
            let h = 60.0 * (g - b) / (r - b);
            smoothstep(0.0, 16.0, h) * (1.0 - smoothstep(38.0, 60.0, h))
        } else {
            0.0
        }
    }

    #[inline]
    fn vibrance_gain(&self, rgb: [f32; 3], lin: [f32; 3], y: f32) -> f32 {
        if self.vibrance == 0.0 {
            return 1.0;
        }
        let skin = Self::skin_weight(rgb);
        if self.vibrance > 0.0 {
            // Exact fractional headroom along the constant-luminance ray to
            // the linear [0, 1]^3 gamut boundary (0 on boundary, 1 at gray).
            // Mapping rest -> rest^p gives f = (1 - rest^p) / (1 - rest),
            // which is C-infinity smooth, equals p at gray, equals 1 on the
            // boundary, and keeps positive Vibrance inside [0, 1]^3.
            let mn = lin[0].min(lin[1]).min(lin[2]);
            let mx = lin[0].max(lin[1]).max(lin[2]);
            let rest_lo = if y > 1e-6 {
                (mn / y).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rest_hi = if 1.0 - y > 1e-6 {
                ((1.0 - mx) / (1.0 - y)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rest = rest_lo.min(rest_hi);
            let d = 1.0 - rest;
            let v = self.vibrance / 100.0;
            let p = if self.smooth {
                1.0 + (0.55 * v + 1.95 * v * v) * (1.0 - 0.50 * skin)
            } else {
                1.0 + (0.75 * v + 1.50 * v * v) * (1.0 - 0.25 * skin)
            };
            if d > 1e-5 {
                (1.0 - rest.powf(p)) / d
            } else {
                p
            }
        } else {
            let mx = rgb[0].max(rgb[1]).max(rgb[2]);
            let mn = rgb[0].min(rgb[1]).min(rgb[2]);
            let cur_sat = if mx > 1e-4 { (mx - mn) / mx } else { 0.0 };
            let v = -self.vibrance / 100.0;
            let drop = v * (0.94 - 0.28 * cur_sat) * (1.0 - 0.08 * skin);
            (1.0 - drop).max(0.0)
        }
    }

    #[inline]
    pub(super) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let lin = rgb.map(color::srgb_linearize);
        let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
        let f = (self.sat_factor * self.vibrance_gain(rgb, lin, y)).max(0.0);
        if f == 0.0 {
            return [color::srgb_gamma(y.clamp(0.0, 1.0)); 3];
        }
        lin.map(|c| color::srgb_gamma((y + (c - y) * f).clamp(0.0, 1.0)))
    }
}
