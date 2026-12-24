//! Linear-light Saturation and Vibrance for V2 SDR edits (#496).
//! Scaling chroma around linear Rec.709 luminance avoids the dark/bright
//! lightness shifts caused by gamma-space luma interpolation, while keeping
//! channel ordering, exact gray at Saturation -100, and smooth transitions
//! near full saturation and skin hues.
use crate::color;
use crate::render::smoothstep;

const VIBRANCE_EXP: f32 = 0.65;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LinearColor {
    sat_factor: f32,
    vibrance: f32,
    smooth: bool,
    knee: f32,
    join: f32,
}

impl LinearColor {
    pub(super) fn new(saturation: f32, vibrance: f32, smooth: bool) -> Option<Self> {
        if saturation == 0.0 && vibrance == 0.0 {
            return None;
        }
        let upper = ((vibrance - 50.0) / 50.0).clamp(0.0, 1.0);
        let knee = 0.16 * (1.0 + upper * upper);
        Some(Self {
            sat_factor: (1.0 + saturation / 100.0).max(0.0),
            vibrance,
            smooth,
            knee,
            join: knee.powf(VIBRANCE_EXP),
        })
    }

    #[inline]
    fn positive_weight(&self, rest: f32) -> f32 {
        if self.smooth && rest < self.knee {
            let t = rest / self.knee;
            let t2 = t * t;
            self.join * t * (1.0 + (1.0 - VIBRANCE_EXP) * 0.25 * (1.0 - t2 * t2))
        } else {
            rest.powf(VIBRANCE_EXP)
        }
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
    pub(super) fn vibrance_gain(&self, rgb: [f32; 3]) -> f32 {
        if self.vibrance == 0.0 {
            return 1.0;
        }
        let mx = rgb[0].max(rgb[1]).max(rgb[2]);
        let mn = rgb[0].min(rgb[1]).min(rgb[2]);
        let cur_sat = if mx > 1e-4 { (mx - mn) / mx } else { 0.0 };
        let skin = Self::skin_weight(rgb);
        if self.vibrance > 0.0 {
            let v = self.vibrance / 100.0;
            let resp = self.positive_weight(1.0 - cur_sat);
            if self.smooth {
                1.0 + (0.58 * v + 1.08 * v * v) * (1.0 - 0.50 * skin) * resp
            } else {
                1.0 + (0.95 * v + 0.70 * v * v) * (1.0 - 0.15 * skin) * resp
            }
        } else {
            let v = -self.vibrance / 100.0;
            let drop = v * (0.94 - 0.28 * cur_sat) * (1.0 - 0.08 * skin);
            (1.0 - drop).max(0.0)
        }
    }

    #[inline]
    pub(super) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let lin = rgb.map(color::srgb_linearize);
        let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
        let f = (self.sat_factor * self.vibrance_gain(rgb)).max(0.0);
        if f == 0.0 {
            return [color::srgb_gamma(y.clamp(0.0, 1.0)); 3];
        }
        lin.map(|c| color::srgb_gamma((y + (c - y) * f).clamp(0.0, 1.0)))
    }
}
