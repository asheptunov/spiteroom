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

mod picker;

/// Roll each linear channel independently. Raising one channel must not
/// reduce the others, even when the brightest channel changes.
#[inline]
pub(crate) fn roll_highlights(rgb: [f32; 3], [knee, softness]: [f32; 2]) -> [f32; 3] {
    if softness > 0.0 {
        rgb.map(|value| {
            if value > knee {
                knee + (value - knee) / (1.0 + softness * (value - knee))
            } else {
                value
            }
        })
    } else {
        rgb
    }
}

/// Blended luminance-preserving highlight rolloff for linear ProPhoto RGB DCP
/// camera tone (#658): preserves bright highlight hue/chroma (25% luminance-
/// scaled with constant-Y gamut pull) while keeping 75% per-channel rolloff so
/// overexposed highlights desaturate naturally toward white without cyan casts,
/// colored ramps never dim, and neutrals match [`roll_highlights`] bit-for-bit.
#[inline]
pub(crate) fn roll_highlights_prophoto(rgb: [f32; 3], [knee, softness]: [f32; 2]) -> [f32; 3] {
    if softness <= 0.0 {
        return rgb;
    }
    let per_ch = roll_highlights(rgb, [knee, softness]);
    let y = 0.288_040_2 * rgb[0] + 0.711_874_1 * rgb[1] + 0.000_085_7 * rgb[2];
    if y <= knee {
        return per_ch;
    }
    let y_rolled = knee + (y - knee) / (1.0 + softness * (y - knee));
    let s = y_rolled / y;
    let mut luma_out = rgb.map(|c| c * s);
    let peak = luma_out[0].max(luma_out[1]).max(luma_out[2]);
    let hi_knee = y_rolled.clamp(0.88, 0.995);
    if peak > hi_knee && y_rolled < 1.0 {
        let hi_soft = (1.0 - hi_knee).recip();
        let peak_rolled = hi_knee + (peak - hi_knee) / (1.0 + hi_soft * (peak - hi_knee));
        if peak_rolled < peak && peak > y_rolled + 1e-6 {
            let t = ((peak_rolled - y_rolled) / (peak - y_rolled)).clamp(0.0, 1.0);
            luma_out = luma_out.map(|c| y_rolled + t * (c - y_rolled));
        }
    }
    const CHROMA_KEEP: f32 = 0.25;
    std::array::from_fn(|i| per_ch[i] + CHROMA_KEEP * (luma_out[i] - per_ch[i]))
}

/// Fixed x-positions (display domain, sRGB-encoded) of the base tone curve's
/// knots. Only the y-values are fit — fixed x keeps the parameter space small
/// and the curve identifiable. Denser toward the shadows, where camera looks
/// bend hardest.
pub const BASE_CURVE_XS: [f32; 8] = [0.0, 0.1, 0.25, 0.4, 0.55, 0.7, 0.85, 1.0];

/// Default display-referred tone curve for DCP Camera tone (`dcp_camera_tone`),
/// with a gentler shadow toe and highlight shoulder matching Adobe Standard
/// without altering `Profile::Camera`'s calibrated `base_curve` (#649).
pub(crate) const DCP_DEFAULT_BASE_CURVE: [f32; 8] =
    [0.0, 0.036, 0.190, 0.384, 0.592, 0.758, 0.870, 1.0];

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

    /// Highlight shoulder on the linear-light value after exposure gain: a
    /// rational soft knee `[start, softness]` compressing values above
    /// `start` (instead of running straight into the hard clip), matching
    /// Lightroom's highlight rolloff under +EV. Softness 0 disables it.
    pub exposure_shoulder: [f32; 2],
    /// Contrast slider response scale `[neg, pos]`: multiplies the normalized
    /// slider value before the S-curve blend (per sign — Lightroom's − reach
    /// differs from its +). Strengths above 1 compose the S-curve onto
    /// itself, so the response keeps growing past a full blend.
    pub contrast_scale: [f32; 2],
    /// Response exponent on the normalized slider value `|v|` for
    /// [highlights, shadows, whites, blacks]: 1 = linear response, <1 = the
    /// slider does most of its work early, >1 = late. Lightroom's tonal
    /// sliders are not linear in effect across their range.
    pub tone_gamma: [f32; 4],
    /// Peak lift a full highlights slider applies `[neg, pos]`.
    pub highlights_strength: [f32; 2],
    /// The highlight region's smoothstep window `[lo, hi]` on the display
    /// value — where the lift fades in.
    pub highlights_window: [f32; 2],
    /// Peak lift a full shadows slider applies `[neg, pos]`.
    pub shadows_strength: [f32; 2],
    /// The shadow region's smoothstep window `[lo, hi]` — where the lift
    /// fades *out*.
    pub shadows_window: [f32; 2],
    /// How far a full whites slider shifts the white point `[neg, pos]`.
    pub whites_range: [f32; 2],
    /// How far a full blacks slider shifts the black point `[neg, pos]`.
    pub blacks_range: [f32; 2],

    /// Saturation slider response `[neg, pos]`: chroma factor is
    /// `1 + sign·scale·|v|^gamma` with `v` the normalized slider value.
    pub saturation_scale: [f32; 2],
    /// Saturation response exponents `[neg, pos]`.
    pub saturation_gamma: [f32; 2],
    /// Vibrance slider response `[neg, pos]` (like saturation but weighted
    /// away from already-saturated pixels).
    pub vibrance_scale: [f32; 2],
    /// Exponent on the `(1 − current saturation)` vibrance weight: higher
    /// spares saturated pixels more aggressively.
    pub vibrance_sat_weight: f32,

    /// Dehaze slider response `[neg, pos]`: how much (white) airlight veil a
    /// full slider blends in (−, `v' = v(1−d) + d`) or subtracts out (+,
    /// `v' = (v−d)/(1−d)`), applied **display-referred** in the tone LUT.
    pub dehaze_strength: [f32; 2],
    /// S-contrast blended in per unit of dehaze, on top of the veil term.
    /// The fit lands negative: the veil add/subtract already over-rotates
    /// contrast relative to Lightroom, so this term relaxes it back.
    pub dehaze_contrast: f32,
    /// Chroma gain per unit of positive dehaze (Lightroom's dehaze visibly
    /// saturates as it cuts haze; negative dehaze desaturates by the same
    /// factor mirrored).
    pub dehaze_chroma: f32,

    /// Sharpening gain per unit of normalized amount (`amount/100`): the
    /// unsharp-mask strength a slider at 100 applies to the luma high-pass.
    /// 1.0 = classic USM percentage semantics; to be fit against Lightroom's
    /// Detail-panel response (#90).
    pub sharpen_scale: f32,
    /// Soft-knee width (display units) compressing the luma high-pass at
    /// detail 0 — caps halo overshoot on strong edges. The detail slider
    /// blends from this compressed signal back to the raw high-pass.
    pub sharpen_detail_knee: f32,
    /// Blurred-luma gradient magnitude (display units/pixel) treated as a
    /// "full" edge by the masking threshold: masking 100 keeps only edges
    /// this strong.
    pub sharpen_mask_gradient: f32,

    /// Monochrome profile channel-mixer weights (linear sRGB → gray),
    /// normalized to sum 1 at use. Rec.709 luma would be neutral; the fit
    /// matches Lightroom's Adobe Monochrome mix.
    pub mono_weights: [f32; 3],
    /// Extra baseline exposure (EV) the Monochrome profile applies on top of
    /// the camera base look (B&W profiles typically render a touch brighter).
    pub mono_exposure_offset_ev: f32,

    /// Color-25 noise-reduction blend (0 = off, 1 = full): how far each
    /// pixel's chroma moves toward the guided-filtered quarter-res target.
    /// Higher user amounts strengthen the filter without overshooting this
    /// blend; Luminance has its own user amount and reuses the support below.
    pub chroma_nr_strength: f32,
    /// Guided-filter radius for the chroma NR, in quarter-res pixels (n ≈
    /// 4n px of full-res support).
    pub chroma_nr_radius: f32,
    /// Guided-filter edge threshold (variance units of the quarter-res luma
    /// guide): smaller preserves more chroma edges, larger smooths harder.
    pub chroma_nr_epsilon: f32,

    /// Custom-WB **temperature gain**: scales the user's mired offset from
    /// the as-shot label before it drives the illuminant model, mapping
    /// Lightroom's Kelvin scale onto ours. 1.0 = trust the CCT model as-is.
    pub wb_temp_gain: f32,
    /// Custom-WB **tint gain**: same for the tint axis (LR tint units per
    /// model tint unit).
    pub wb_tint_gain: f32,
    /// Mired offset between what our CCT-model inversion estimates for the
    /// as-shot multipliers and what Lightroom *labels* the same white balance
    /// (our estimator reads this sensor's neutrals cooler than LR does). The
    /// user's Kelvin value is interpreted against the corrected label, so
    /// dialing in LR's as-shot numbers reproduces the as-shot render.
    pub wb_temp_bias_mired: f32,
    /// Same label correction for the tint axis, in tint units.
    pub wb_tint_bias: f32,
}

impl Calibration {
    /// Pick the `[neg, pos]` response entry for a signed, normalized slider
    /// value.
    pub fn signed(pair: [f32; 2], v: f32) -> f32 {
        if v < 0.0 {
            pair[0]
        } else {
            pair[1]
        }
    }

    /// The white-balance **label** — `(temperature_K, tint)` on Lightroom's
    /// scale — to show for a camera whose raw as-shot estimate is
    /// `(temp0, tint0)` (from [`crate::color::estimate_temp_tint`]).
    ///
    /// Our CCT-model inversion reads the sensor's as-shot neutral cooler than
    /// Lightroom labels it; this applies the fitted label correction
    /// ([`Self::wb_temp_bias_mired`] / [`Self::wb_tint_bias`]) so the numbers
    /// match what Lightroom reports. Feeding this label into a
    /// [`crate::develop::WhiteBalance::Custom`] reproduces the As-shot render
    /// exactly (it lands on the anchor in [`crate::render`]'s `effective_wb`),
    /// so the develop UI uses it to display temp/tint in As-shot mode and to
    /// seed Custom on switch — the toggle round-trips with no visible change.
    pub fn as_shot_wb_label(&self, temp0: f32, tint0: f32) -> (f32, f32) {
        let label_mired = 1e6 / temp0 + self.wb_temp_bias_mired;
        (1e6 / label_mired.max(20.0), tint0 + self.wb_tint_bias)
    }
}

impl Default for Calibration {
    fn default() -> Self {
        Calibration {
            base_exposure_ev: 0.8855,
            base_curve: [0.0, 0.0163, 0.1792, 0.3841, 0.5908, 0.7662, 0.8774, 1.0],
            look_matrix: [
                [1.0009, -0.0005, -0.0004],
                [-0.0121, 1.0087, 0.0034],
                [0.0569, 0.0066, 0.9365],
            ],
            base_chroma: 1.0024,
            chroma_by_luma: [1.0357, 0.9686, 1.0274, 1.2762],
            wb_trim: [1.0097, 1.0027],
            exposure_shoulder: [0.599, 2.096],
            contrast_scale: [1.1532, 1.2690],
            tone_gamma: [0.8448, 1.0182, 1.5478, 1.4347],
            highlights_strength: [0.0497, 0.0552],
            highlights_window: [0.0, 1.0],
            shadows_strength: [0.0701, 0.0705],
            shadows_window: [0.0, 1.0],
            whites_range: [0.0794, 0.1891],
            blacks_range: [0.2325, 0.1363],
            saturation_scale: [1.0574, 1.5533],
            saturation_gamma: [0.9158, 1.0520],
            vibrance_scale: [1.2896, 1.2122],
            vibrance_sat_weight: 0.3348,
            dehaze_strength: [0.3906, 0.2148],
            dehaze_contrast: -0.8264,
            dehaze_chroma: 0.6506,
            sharpen_scale: 1.0,
            sharpen_detail_knee: 0.05,
            sharpen_mask_gradient: 0.3,
            mono_weights: [0.2487, 0.6207, 0.0],
            mono_exposure_offset_ev: 0.0444,
            chroma_nr_strength: 1.0,
            chroma_nr_radius: 3.0,
            chroma_nr_epsilon: 6.31e-5,
            wb_temp_gain: 0.9174,
            wb_tint_gain: 1.2346,
            wb_temp_bias_mired: -23.26,
            wb_tint_bias: -8.14,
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
        // Knot count is tiny (8 for the base curve); a linear scan beats
        // binary search setup.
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
    fn as_shot_wb_label_applies_the_fitted_bias() {
        // The label is the raw estimate corrected by the fitted bias: in mired
        // for temperature (`1e6/temp0 + wb_temp_bias_mired`) and additively for
        // tint. A negative mired bias reads *warmer* (higher Kelvin) than the
        // raw estimate.
        let calib = Calibration::default();
        let (temp0, tint0) = (5000.0_f32, 5.0_f32);
        let (temp, tint) = calib.as_shot_wb_label(temp0, tint0);

        let expect_mired = 1e6 / temp0 + calib.wb_temp_bias_mired;
        assert!((1e6 / temp - expect_mired).abs() < 1e-2, "temp label mired");
        assert!(
            (tint - (tint0 + calib.wb_tint_bias)).abs() < 1e-4,
            "tint label"
        );
        // Default bias is negative mired, so the label is warmer than the raw
        // estimate.
        assert!(temp > temp0, "negative mired bias should warm the label");
    }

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

    #[test]
    fn prophoto_shoulder_retains_highlight_chroma_and_stays_below_one() {
        let sh = [0.599, (1.0f32 - 0.599).recip()];
        // Neutrals match per-channel roll_highlights bit-for-bit.
        for v in [0.2, 0.6, 1.5, 4.0] {
            assert_eq!(
                roll_highlights_prophoto([v; 3], sh),
                roll_highlights([v; 3], sh)
            );
        }
        // Bright green highlight keeps strictly more green separation than pure per-channel
        // rolloff while keeping every channel strictly below 1.0 (#658).
        let green_hi = [1.3, 1.9, 1.2];
        let per = roll_highlights(green_hi, sh);
        let blended = roll_highlights_prophoto(green_hi, sh);
        assert!(blended.iter().all(|&c| c < 1.0));
        let sep = |rgb: [f32; 3]| rgb[1] - 0.5 * (rgb[0] + rgb[2]);
        assert!(
            sep(blended) > sep(per) * 1.4,
            "blended={blended:?} per={per:?}"
        );
    }
}
