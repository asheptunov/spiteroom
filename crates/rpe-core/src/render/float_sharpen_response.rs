//! How strongly Precision sharpening acts on each pixel (#715).
//!
//! Measured on Lightroom exports of 13 photos at ISO 100 to 12800 with its
//! default sharpening. Strength depends on brightness and on how strong the
//! detail already is. It doesn't depend on ISO, so there is no noise term.
//! Amount, Radius and Detail away from their defaults are extrapolated.

/// Gaussian width in pixels at a Radius of 1.
pub(super) const SIGMA: f32 = 0.6;

/// Local brightness (encoded luma) and strength at Amount 40, Detail 25.
/// Shadows get little, so their noise stays quiet.
const STRENGTH: [(f32, f32); 9] = [
    (0., 0.2),
    (0.08, 0.2),
    (0.16, 1.37),
    (0.25, 2.03),
    (0.35, 2.54),
    (0.5, 2.96),
    (0.7, 2.15),
    (0.9, 2.74),
    (1., 0.),
];
/// X-Trans photos need the same curve, this much stronger. Measured on seven
/// photos after the filter in `demosaic/xtrans.rs`.
pub(super) const XTRANS: f32 = 1.75;
/// Gain at Amount 40.
const REFERENCE: f32 = 0.4;
/// Detail stronger than this is lifted less and less, which limits halos.
const LIGHT_LIMIT: f32 = 0.051;
const DARK_LIMIT: f32 = 0.046;
/// Below this brightness the dark limit shrinks in proportion, so edges in
/// shadows don't sink to black.
const SHADOW: f32 = 0.46;

fn strength(luma: f32) -> f32 {
    let i = STRENGTH
        .partition_point(|&(x, _)| x < luma)
        .clamp(1, STRENGTH.len() - 1);
    let ((x0, y0), (x1, y1)) = (STRENGTH[i - 1], STRENGTH[i]);
    y0 + (y1 - y0) * ((luma - x0) / (x1 - x0)).clamp(0., 1.)
}

/// Change in luma for `high`, the difference from the blurred luma.
/// `gain` combines Amount, masking and mask coverage. `detail` is 0 to 1.
///
/// `noise_kept` is the share of noise left by the Luminance slider. Lightroom
/// limits noise dots as if at full size, before smoothing. Shrinking the limit
/// with the noise has the same effect, and slightly more strength keeps edges
/// as crisp. Fitted at Luminance 35.
#[inline]
pub(super) fn delta(high: f32, blurred: f32, gain: f32, detail: f32, noise_kept: f32) -> f32 {
    let limit = if high > 0. {
        LIGHT_LIMIT
    } else {
        DARK_LIMIT * (blurred / SHADOW).clamp(0.05, 1.)
    };
    // Both equal 1 at the default Detail of 25.
    let texture = (2.5 + 2.05 * detail) / (2.5 + 2.05 * 0.25);
    let limit = limit * (0.5 + 2. * detail) * noise_kept.max(0.2);
    let gain = gain / REFERENCE * (1. + 0.36 * (1. - noise_kept));
    gain * strength(blurred) * texture * high / (1. + (high / limit).powi(2)).sqrt()
}

/// Change a pixel's luma by `d` and scale its color to match, as Lightroom
/// does. Adding the same amount to every channel would gray out strong colors.
/// It could also only brighten them, because their weakest channel is already
/// at zero.
#[inline]
pub(super) fn apply(rgb: [f32; 3], luma: f32, d: f32) -> [f32; 3] {
    let scale = ((luma + d) / luma.max(1e-4)).max(0.);
    rgb.map(|c| (c * scale).clamp(c.min(0.), c.max(1.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strong_colors_darken_as_much_as_they_brighten_and_keep_their_hue() {
        let yellow = [0.75, 0.52, 0.];
        let luma = 0.2126 * 0.75 + 0.7152 * 0.52;
        for d in [0.05, -0.05] {
            let out = apply(yellow, luma, d);
            let after = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
            assert!((after - luma - d).abs() < 1e-6);
            assert!((out[0] / out[1] - yellow[0] / yellow[1]).abs() < 1e-5 && out[2] == 0.);
        }
        assert_eq!(apply([0.; 3], 0., 0.1), [0.; 3]);
        assert_eq!(apply([1., 0.9, 0.8], 0.91, 0.2)[0], 1.);
    }

    #[test]
    fn luminance_noise_reduction_tightens_the_limit_but_keeps_fine_detail() {
        let at = |high, kept| delta(high, 0.5, 0.4, 0.25, kept);
        assert!(at(0.005, 0.45) > at(0.005, 1.));
        assert!(at(0.08, 0.45) < 0.65 * at(0.08, 1.));
        assert!(at(0.08, 0.) > 0.);
    }

    #[test]
    fn midtones_get_more_than_shadows_and_every_control_adds() {
        let at = |luma| delta(0.01, luma, 0.4, 0.25, 1.);
        assert!(at(0.05) < 0.1 * at(0.45));
        assert!(at(0.45) > 0.02);
        assert!(delta(0.01, 0.5, 0.8, 0.25, 1.) > at(0.5));
        assert!(delta(0.01, 0.5, 0.4, 1., 1.) > at(0.5));
        for i in 0..=1000 {
            let luma = i as f32 / 1000.;
            assert!((strength(luma) - strength(luma + 0.001)).abs() < 0.04);
        }
        assert_eq!(delta(0., 0.5, 0.4, 0.25, 1.), 0.);
    }

    #[test]
    fn strong_edges_level_off_and_shadows_do_not_sink_to_black() {
        let lift = |high: f32, luma| delta(high, luma, 0.4, 0.25, 1.) / high;
        assert!(lift(0.1, 0.5) < 0.5 * lift(0.005, 0.5));
        let mut last = 0.;
        for i in 1..200 {
            let v = delta(i as f32 / 200., 0.5, 0.4, 0.25, 1.);
            assert!(v >= last && v < 0.16);
            last = v;
        }
        assert!(delta(-0.1, 0.15, 0.4, 0.25, 1.).abs() < 0.5 * delta(0.1, 0.15, 0.4, 0.25, 1.));
    }
}
