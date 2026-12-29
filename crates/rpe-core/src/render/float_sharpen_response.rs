//! How strongly Precision sharpening acts on each pixel (#715).
//!
//! Measured on Lightroom exports of 13 photos at ISO 100 to 12800 with its
//! default sharpening. Strength depends on brightness and on how far the detail
//! stands out from its surroundings, not on ISO or noise reduction.
//! Amount, Radius and Detail away from their defaults are extrapolated.

/// Gaussian width in pixels at a Radius of 1.
pub(super) const SIGMA: f32 = 0.6;
/// Width of the surroundings that detail is compared with, relative to SIGMA.
pub(super) const AROUND: f32 = 2. / SIGMA;
/// Detail beyond this many times the typical strength around it is lifted less
/// and less. Without this, the strongest noise shows as bright and dark dots.
const LOCAL_LIMIT: f32 = 1.5;

/// Local brightness (encoded luma) and strength at Amount 40, Detail 25.
/// Shadows get little, so their noise stays quiet.
const STRENGTH: [(f32, f32); 9] = [
    (0., 0.26),
    (0.08, 0.26),
    (0.16, 1.78),
    (0.25, 2.64),
    (0.35, 3.3),
    (0.5, 3.85),
    (0.7, 2.8),
    (0.9, 3.56),
    (1., 0.),
];
/// X-Trans photos need the same curve, this much stronger. Measured on seven
/// photos after the filter in `demosaic/xtrans.rs`.
pub(super) const XTRANS: f32 = 1.65;
/// Gain at Amount 40.
const REFERENCE: f32 = 0.4;
/// Detail stronger than this is lifted less and less, which limits halos.
const LIGHT_LIMIT: f32 = 0.038;
const DARK_LIMIT: f32 = 0.0345;
/// Below this brightness the dark limit shrinks in proportion, so edges in
/// shadows don't sink to black.
const SHADOW: f32 = 0.46;

#[inline]
fn detail_factors(detail: f32) -> [f32; 2] {
    // Both equal 1 at the default Detail of 25.
    let texture = (2.5 + 2.05 * detail) / (2.5 + 2.05 * 0.25);
    let room = (0.5 + 2. * detail).powi(2);
    [texture, room]
}

/// Parameters for the same response on the GPU. The strength curve
/// follows the eight scalars in the shader's Look structure.
pub(super) fn parameters(gain: f32, detail: f32) -> impl Iterator<Item = f32> {
    let [texture, room] = detail_factors(detail);
    [
        gain / REFERENCE,
        texture,
        room,
        LIGHT_LIMIT,
        DARK_LIMIT,
        SHADOW,
        LOCAL_LIMIT * LOCAL_LIMIT,
        COLOR_SHARE,
    ]
    .into_iter()
    .chain(STRENGTH.into_iter().flat_map(|(x, y)| [x, y]))
}

fn strength(luma: f32) -> f32 {
    let i = STRENGTH
        .partition_point(|&(x, _)| x < luma)
        .clamp(1, STRENGTH.len() - 1);
    let ((x0, y0), (x1, y1)) = (STRENGTH[i - 1], STRENGTH[i]);
    y0 + (y1 - y0) * ((luma - x0) / (x1 - x0)).clamp(0., 1.)
}

/// Change in luma for `high`, the difference from the blurred luma. `around` is
/// the mean of `high` squared nearby. `gain` combines Amount, masking and mask
/// coverage. `detail` is 0 to 1.
#[inline]
pub(super) fn delta(high: f32, around: f32, blurred: f32, gain: f32, detail: f32) -> f32 {
    let limit = if high > 0. {
        LIGHT_LIMIT
    } else {
        DARK_LIMIT * (blurred / SHADOW).clamp(0.05, 1.)
    };
    let [texture, room] = detail_factors(detail);
    let square = high * high;
    let over = square / (limit * limit) + square / (LOCAL_LIMIT * LOCAL_LIMIT * around + 1e-9);
    gain / REFERENCE * strength(blurred) * texture * high / (1. + over / room).sqrt()
}

/// Share of a brightness change that also scales the color. The rest adds the
/// same amount to every channel. Lightroom's color follows its sharpening this
/// much; with all of it, noise in brightness turns into noise in saturation.
const COLOR_SHARE: f32 = 0.6;

/// Change a pixel's luma by `d`. Strong colors keep most of their saturation,
/// and can also darken when their weakest channel is already at zero.
#[inline]
pub(super) fn apply(rgb: [f32; 3], luma: f32, d: f32) -> [f32; 3] {
    let scale = ((luma + d) / luma.max(1e-4)).max(0.);
    let factor = 1. + COLOR_SHARE * (scale - 1.);
    let same = (1. - COLOR_SHARE) * d;
    rgb.map(|c| (c * factor + same).clamp(c.min(0.), c.max(1.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strong_colors_darken_as_much_as_they_brighten_and_nearly_keep_their_hue() {
        let yellow = [0.75, 0.52, 0.];
        let luma = 0.2126 * 0.75 + 0.7152 * 0.52;
        for d in [0.05, -0.05] {
            let out = apply(yellow, luma, d);
            let after = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
            assert!((after - luma - d).abs() < 0.002);
            assert!((out[0] / out[1] - yellow[0] / yellow[1]).abs() < 0.03);
            // Blue stays at zero or rises by the shared part of the change.
            assert!((0. ..=0.021).contains(&out[2]));
        }
        // Gray stays gray, also from black.
        assert_eq!(apply([0.; 3], 0., 0.1), [0.04; 3]);
        assert_eq!(apply([0.; 3], 0., -0.1), [0.; 3]);
        assert_eq!(apply([1., 0.9, 0.8], 0.91, 0.2)[0], 1.);
    }

    #[test]
    fn color_follows_a_brightness_change_partly() {
        let out = apply([0.6, 0.4, 0.2], 0.42, 0.042);
        // A tenth brighter, so all channels rise by 6% and 0.4 * 0.042.
        for (out, before) in out.into_iter().zip([0.6f32, 0.4, 0.2]) {
            assert!((out - before * 1.06 - 0.0168).abs() < 1e-6);
        }
    }

    /// Detail `high` in surroundings of typical strength `around`.
    fn at(high: f32, around: f32, luma: f32) -> f32 {
        delta(high, around * around, luma, 0.4, 0.25)
    }

    #[test]
    fn dots_that_stand_out_from_the_grain_get_less_at_any_noise_level() {
        for noise in [0.002, 0.01, 0.02] {
            let typical = at(noise, noise, 0.5) / noise;
            let dot = at(3. * noise, noise, 0.5) / (3. * noise);
            assert!(dot < 0.6 * typical, "{noise}: {dot} {typical}");
            // The same detail within texture of its own strength keeps its lift.
            assert!(at(3. * noise, 3. * noise, 0.5) > 1.2 * at(3. * noise, noise, 0.5));
        }
    }

    #[test]
    fn midtones_get_more_than_shadows_and_every_control_adds() {
        let square = 0.01 * 0.01;
        assert!(at(0.01, 0.01, 0.05) < 0.1 * at(0.01, 0.01, 0.45));
        assert!(at(0.01, 0.01, 0.45) > 0.02);
        assert!(delta(0.01, square, 0.5, 0.8, 0.25) > at(0.01, 0.01, 0.5));
        assert!(delta(0.01, square, 0.5, 0.4, 1.) > at(0.01, 0.01, 0.5));
        for i in 0..=1000 {
            let luma = i as f32 / 1000.;
            assert!((strength(luma) - strength(luma + 0.001)).abs() < 0.05);
        }
        assert_eq!(at(0., 0., 0.5), 0.);
    }

    #[test]
    fn strong_edges_level_off_and_shadows_do_not_sink_to_black() {
        assert!(at(0.1, 0.1, 0.5) < 0.5 * 20. * at(0.005, 0.005, 0.5));
        let mut last = 0.;
        for i in 1..200 {
            let high = i as f32 / 200.;
            let v = at(high, high, 0.5);
            assert!(v >= last && v < 0.2);
            last = v;
        }
        assert!(at(-0.1, 0.1, 0.15).abs() < 0.5 * at(0.1, 0.1, 0.15));
    }
}
