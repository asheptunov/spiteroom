//! Linear-light Saturation and Vibrance for V2 SDR edits (#496).
//! Scaling chroma around linear Rec.709 luminance avoids the dark/bright
//! lightness shifts caused by gamma-space luma interpolation, while keeping
//! channel ordering, exact gray at Saturation -100, and smooth gamut-safe
//! roll-off near full saturation and warm skin hues.
use super::vibrance_table::VibranceTable;
use crate::color;
use crate::develop::{DevelopSettings, ProcessVersion, V2Minor};
use crate::render::smoothstep;
use std::sync::Arc;

/// How an edit applies Saturation and Vibrance in linear light.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Rule {
    /// Vibrance raises chroma at the same luminance.
    V2_1,
    /// Vibrance follows [`VibranceTable`].
    V2_2,
}

impl Rule {
    /// `None` for edits that still adjust gamma-encoded color.
    pub(super) fn new(edit: &DevelopSettings) -> Option<Self> {
        (edit.process_version == ProcessVersion::V2 && edit.linear_color_adjust).then_some(
            match edit.v2_minor {
                V2Minor::V2_0 | V2Minor::V2_1 => Self::V2_1,
                V2Minor::V2_2 => Self::V2_2,
            },
        )
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct LinearColor {
    sat_factor: f32,
    /// Zero where the table applies Vibrance.
    vibrance: f32,
    smooth: bool,
    table: Option<Arc<VibranceTable>>,
}

impl LinearColor {
    pub(super) fn new(rule: Rule, saturation: f32, vibrance: f32, smooth: bool) -> Option<Self> {
        if saturation == 0.0 && vibrance == 0.0 {
            return None;
        }
        let (vibrance, table) = match rule {
            Rule::V2_1 => (vibrance, None),
            Rule::V2_2 => (0., VibranceTable::new(vibrance)),
        };
        Some(Self {
            sat_factor: (1.0 + saturation / 100.0).max(0.0),
            vibrance,
            smooth,
            table,
        })
    }

    /// C1-continuous warm orange/skin weight in [0, 1] for negative Vibrance,
    /// vanishing smoothly with zero derivative at red (0°) and yellow (60°).
    #[inline]
    fn skin_weight([r, g, b]: [f32; 3]) -> f32 {
        if r > g && g > b {
            let h = 60.0 * (g - b) / (r - b);
            smoothstep(0.0, 16.0, h) * (1.0 - smoothstep(38.0, 60.0, h))
        } else {
            0.0
        }
    }

    /// C1-continuous red/pink/skin protection weight in [0, 1] for positive
    /// Vibrance, peaking across red-pink (`-12°..+12°`), tapering smoothly
    /// across warm skin (`+12°..+48°`) and rose-magenta (`-55°..-12°`), and
    /// vanishing with zero derivative before yellow (`+60°`) and magenta (`-60°`).
    #[inline]
    fn warm_weight([r, g, b]: [f32; 3]) -> f32 {
        let mn = g.min(b);
        let span = r - mn;
        if r > g && r > b && span > 1e-6 {
            let h = 60.0 * (g - b) / span;
            smoothstep(-55.0, -12.0, h) * (1.0 - smoothstep(12.0, 48.0, h))
        } else {
            0.0
        }
    }

    #[inline]
    fn vibrance_gain(&self, rgb: [f32; 3], lin: [f32; 3], y: f32) -> f32 {
        if self.vibrance == 0.0 {
            return 1.0;
        }
        if self.vibrance > 0.0 {
            let warm = Self::warm_weight(rgb);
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
            // Calm deep linear shadows so faint sensor/fur casts do not explode
            // into red/pink blotches at high positive Vibrance (#631), and
            // taper bright lit tones so high-ISO fur highlights stay natural (#649).
            let shadow_w = 0.22 + 0.78 * smoothstep(0.0, 0.06, y);
            let hi_w = 1.0 - 0.30 * smoothstep(0.20, 0.75, y);
            let luma_w = shadow_w * hi_w;
            let p = if self.smooth {
                1.0 + (0.40 * v + 2.35 * v * v) * (1.0 - 0.72 * warm) * luma_w
            } else {
                1.0 + (0.45 * v + 2.25 * v * v) * (1.0 - 0.65 * warm) * luma_w
            };
            if d > 1e-5 {
                (1.0 - rest.powf(p)) / d
            } else {
                p
            }
        } else {
            let skin = Self::skin_weight(rgb);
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
        let mut lin = lin.map(|c| (y + (c - y) * f).clamp(0.0, 1.0));
        if let Some(table) = &self.table {
            lin = table.apply(lin);
        }
        lin.map(color::srgb_gamma)
    }
}
