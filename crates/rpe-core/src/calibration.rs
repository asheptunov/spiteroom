//! The render pipeline's tunable "look" constants, gathered into one
//! [`Calibration`] value so they can be **fit against reference renders**
//! instead of hand-tuned in place.
//!
//! The pipeline aims for Lightroom parity (see `docs/TESTING.md`): every
//! constant here was fit to minimize the perceptual (CIELAB) difference
//! against Lightroom exports of the `samples/` references, using the
//! `calibrate` example (`cargo run --release -p rpe-core --example calibrate`)
//! and scored by the [`crate::parity`] metric. [`Calibration::default`] is the
//! committed fit; the fitter constructs candidate values and the CI parity
//! gate (`tests/parity_samples.rs`) ratchets the result.

use serde::{Deserialize, Serialize};

/// Fixed x-positions (display domain, sRGB-encoded) of the base tone curve's
/// knots. Only the y-values are fit — fixed x keeps the parameter space small
/// and the curve identifiable. Denser toward the shadows, where camera looks
/// bend hardest.
pub const BASE_CURVE_XS: [f32; 8] = [0.0, 0.1, 0.25, 0.4, 0.55, 0.7, 0.85, 1.0];

/// Tunable constants for the base look and the slider→effect mappings.
///
/// `Default` is the committed calibration (fit as described in the module
/// docs). Non-default values are only meant for the fitting harness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    /// Base-profile **baseline exposure** (EV), applied in linear light before
    /// the color matrix — the analogue of a DNG profile's `BaselineExposure`.
    /// Without it a scene-linear→sRGB render reads far duller/darker than a
    /// camera-matched render.
    pub base_exposure_ev: f32,
    /// Base-profile tone curve: y-values of a monotone cubic spline through
    /// [`BASE_CURVE_XS`], applied per display-referred channel (per-channel
    /// application also adds the gentle saturation a camera look carries).
    /// Identity would be `BASE_CURVE_XS` itself.
    pub base_curve: [f32; 8],
    /// Base-profile **look matrix**, applied in linear sRGB right after the
    /// camera→sRGB matrix (the two are composed into one per-render matrix).
    /// Rows sum to 1 so neutrals stay neutral — it only redistributes hue/
    /// saturation, the counterpart of a DCP profile's hue/sat refinement.
    pub look_matrix: [[f32; 3]; 3],
    /// Base-profile chroma gain (1.0 = neutral): scales chroma around luma to
    /// trim the residual saturation difference the tone curve doesn't absorb.
    pub base_chroma: f32,
    /// Base-profile **chroma-by-luma** gains at luma 0, ⅓, ⅔, 1 (piecewise-
    /// linear between). Camera renderers roll saturation off toward clipping
    /// (hue-preserving highlight handling) and mute it in deep shadows; a
    /// lightness-independent chroma gain can't express either. All 1.0 is
    /// neutral.
    pub chroma_by_luma: [f32; 4],
    /// White-balance trim multipliers `[r, b]` (1.0 = neutral) composed onto
    /// the effective WB multipliers — absorbs the small cast between the
    /// camera-reported neutrals + color matrix and Lightroom's profile.
    pub wb_trim: [f32; 2],

    /// How far a full blacks/whites slider shifts the black/white point.
    pub levels_range: f32,
    /// Peak lift a full highlights/shadows slider applies within its region.
    pub region_strength: f32,
}

impl Default for Calibration {
    fn default() -> Self {
        Calibration {
            base_exposure_ev: 0.887,
            base_curve: [0.0, 0.0160, 0.1793, 0.3834, 0.5901, 0.7649, 0.8719, 1.0],
            look_matrix: [
                [0.9929, 0.0076, -0.0005],
                [-0.0107, 1.0107, 0.0],
                [0.0553, 0.0069, 0.9378],
            ],
            base_chroma: 1.0019,
            chroma_by_luma: [1.0273, 0.9718, 1.0214, 1.2434],
            wb_trim: [1.0095, 1.0030],
            levels_range: 0.25,
            region_strength: 0.3,
        }
    }
}

/// Monotone cubic (Fritsch–Butland) interpolant through `(xs, ys)` — the
/// spline behind [`Calibration::base_curve`]. Monotone ys yield a monotone
/// curve, so a fit can't introduce tone reversals between knots.
pub struct MonotoneSpline {
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// Endpoint-derivative per knot.
    ms: Vec<f32>,
}

impl MonotoneSpline {
    /// Build from knots with strictly increasing `xs` (panics otherwise —
    /// knot positions are compile-time constants, not data).
    pub fn new(xs: &[f32], ys: &[f32]) -> MonotoneSpline {
        assert!(xs.len() == ys.len() && xs.len() >= 2, "need >=2 knots");
        assert!(
            xs.windows(2).all(|w| w[1] > w[0]),
            "knot xs must be strictly increasing"
        );
        let n = xs.len();
        // Secant slopes per interval.
        let d: Vec<f32> = (0..n - 1)
            .map(|i| (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]))
            .collect();
        let mut ms = vec![0.0f32; n];
        ms[0] = d[0];
        ms[n - 1] = d[n - 2];
        for i in 1..n - 1 {
            // Fritsch–Butland: harmonic-mean slope where the secants agree in
            // sign, zero at local extrema — guarantees monotonicity.
            if d[i - 1] * d[i] <= 0.0 {
                ms[i] = 0.0;
            } else {
                let h0 = xs[i] - xs[i - 1];
                let h1 = xs[i + 1] - xs[i];
                ms[i] = 3.0 * (h0 + h1) / ((2.0 * h1 + h0) / d[i - 1] + (h1 + 2.0 * h0) / d[i]);
            }
        }
        MonotoneSpline {
            xs: xs.to_vec(),
            ys: ys.to_vec(),
            ms,
        }
    }

    /// Evaluate at `x` (clamped to the knot range) via cubic Hermite basis.
    pub fn eval(&self, x: f32) -> f32 {
        let n = self.xs.len();
        if x <= self.xs[0] {
            return self.ys[0];
        }
        if x >= self.xs[n - 1] {
            return self.ys[n - 1];
        }
        // Knot count is tiny (6); a linear scan beats binary search setup.
        let i = (0..n - 1).find(|&i| x < self.xs[i + 1]).unwrap_or(n - 2);
        let h = self.xs[i + 1] - self.xs[i];
        let t = (x - self.xs[i]) / h;
        let (t2, t3) = (t * t, t * t * t);
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        h00 * self.ys[i] + h10 * h * self.ms[i] + h01 * self.ys[i + 1] + h11 * h * self.ms[i + 1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spline_interpolates_knots_exactly() {
        let ys = [0.0, 0.05, 0.15, 0.4, 0.6, 0.7, 0.9, 1.0];
        let s = MonotoneSpline::new(&BASE_CURVE_XS, &ys);
        for (&x, &y) in BASE_CURVE_XS.iter().zip(&ys) {
            assert!((s.eval(x) - y).abs() < 1e-6, "at {x}: {} vs {y}", s.eval(x));
        }
    }

    #[test]
    fn spline_is_monotone_between_monotone_knots() {
        let s = MonotoneSpline::new(
            &BASE_CURVE_XS,
            &[0.0, 0.02, 0.05, 0.5, 0.9, 0.95, 0.98, 1.0],
        );
        let mut prev = -1.0f32;
        for i in 0..=1000 {
            let v = s.eval(i as f32 / 1000.0);
            assert!(v >= prev - 1e-6, "reversal at {i}: {v} < {prev}");
            prev = v;
        }
    }

    #[test]
    fn spline_clamps_outside_knot_range() {
        let s = MonotoneSpline::new(&[0.0, 1.0], &[0.2, 0.8]);
        assert_eq!(s.eval(-1.0), 0.2);
        assert_eq!(s.eval(2.0), 0.8);
    }

    #[test]
    fn flat_segment_stays_flat() {
        // A plateau in the knots must not overshoot (classic cubic ringing).
        let s = MonotoneSpline::new(&[0.0, 0.25, 0.5, 0.75, 1.0], &[0.0, 0.5, 0.5, 0.5, 1.0]);
        for i in 0..=100 {
            let x = 0.25 + 0.5 * i as f32 / 100.0;
            assert!((s.eval(x) - 0.5).abs() < 1e-6, "at {x}: {}", s.eval(x));
        }
    }

    #[test]
    fn default_calibration_curve_is_monotone() {
        let c = Calibration::default();
        assert!(c.base_curve.windows(2).all(|w| w[1] >= w[0]));
        assert_eq!(c.base_curve[0], 0.0);
        assert_eq!(c.base_curve[c.base_curve.len() - 1], 1.0);
    }

    #[test]
    fn default_look_matrix_preserves_neutrals() {
        let c = Calibration::default();
        for row in &c.look_matrix {
            let sum: f32 = row.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "row sums to {sum}");
        }
    }
}
