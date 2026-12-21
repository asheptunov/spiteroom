//! Neutral-point adjustments from the edited, displayed image.

use super::Calibration;
use crate::{color, DevelopSettings, Profile, WhiteBalance};

impl Calibration {
    /// Adjust white balance from the active profile's as-shot multipliers,
    /// the camera's XYZ-to-camera matrix and positive linear sRGB sums
    /// over the usable (unclipped) pixels. A neutral sample leaves both
    /// the mode and the exact saved values alone.
    pub fn pick_white_balance(
        &self,
        matrix: &[[f32; 3]; 3],
        as_shot: [f32; 3],
        settings: &DevelopSettings,
        [r, g, b]: [f32; 3],
    ) -> Option<WhiteBalance> {
        if ![r, g, b].iter().all(|v| v.is_finite() && *v > 0.) {
            return None;
        }
        let current = settings.white_balance;
        if r == g && g == b {
            return Some(current);
        }

        // For Linear, undo the display primaries before comparing camera
        // gains. Camera and DCP retain their display-based estimates
        // because their own looks or tone curves can change these colors.
        let [r, g, b] = if settings.profile == Profile::Linear {
            let to_camera = color::invert3(&color::cam_to_srgb(matrix))?;
            let sample = color::mat3_apply(&to_camera, [r, g, b]);
            if !sample.iter().all(|v| v.is_finite() && *v > 0.) {
                return None;
            }
            sample
        } else {
            [r, g, b]
        };
        let (temp, tint) = color::estimate_temp_tint(matrix, as_shot);
        let anchor = 1e6 / temp;
        let label = [anchor + self.wb_temp_bias_mired, tint + self.wb_tint_bias];
        let start = match current {
            WhiteBalance::AsShot => label,
            WhiteBalance::Custom { temperature, tint } => [1e6 / temperature, tint],
        };
        // Match render::effective_wb. The camera's as-shot multipliers
        // divided by its model anchor are constant across slider changes,
        // so they cancel when solving for a *relative* correction.
        let gains = |[m, t]: [f32; 2]| {
            let m = anchor + self.wb_temp_gain * (m - label[0]);
            let t = tint + self.wb_tint_gain * (t - label[1]);
            color::wb_multipliers_for(matrix, 1e6 / m.max(20.), t)
        };
        let [r0, _, b0] = gains(start);
        let target = [r0 * (g / r), b0 * (g / b)];
        let error = |point| {
            let [red, _, blue] = gains(point);
            (red / target[0]).ln().powi(2) + (blue / target[1]).ln().powi(2)
        };

        // Refine from the current setting in user mired/tint units.
        // Searching locally avoids a second global inversion and handles
        // correction near the slider limits without rounding the seed.
        // An As Shot reading can fall outside Custom's range. Switch
        // modes only if a legal setting actually improves on that reading.
        let mut best = start;
        let mut distance = error(best);
        let mut step = 64.;
        for _ in 0..64 {
            let [m, t] = best;
            for (dm, dt) in [(step, 0.), (-step, 0.), (0., step), (0., -step)] {
                let point = [(m + dm).clamp(20., 500.), (t + dt).clamp(-150., 150.)];
                let d = error(point);
                if d < distance {
                    best = point;
                    distance = d;
                }
            }
            if best == [m, t] {
                step *= 0.5;
                if step < 0.0001 {
                    break;
                }
            }
        }
        if best == start {
            return Some(current);
        }
        Some(WhiteBalance::Custom {
            temperature: 1e6 / best[0],
            tint: best[1],
        })
    }
}
