//! Over-white transition for the Linear profile in sRGB (#510).
use crate::color::srgb_gamma;

#[cfg(test)]
#[path = "linear_white_tests.rs"]
mod charts;

/// Pin white and preserve the ratios of channel differences in linear light.
/// Linear has no camera shoulder. Measure the fraction above white relative
/// to the peak itself, so the transition can span several stops. The fourth
/// power keeps the weak channels near the sRGB toe quiet just beyond white:
/// one stop above white mixes in 1/16 white, two stops mix in about 32%.
#[inline]
pub(super) fn encode(rgb: [f32; 3]) -> [f32; 3] {
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    if peak <= 1. {
        return rgb.map(srgb_gamma);
    }
    let wash = (1. - 1. / peak).powi(4);
    rgb.map(|v| {
        let relative = v.max(0.) / peak;
        srgb_gamma(relative + (1. - relative) * wash)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color;

    #[test]
    fn linear_srgb_rays_are_ordered_through_white_and_retain_clipped_detail() {
        for ray in [
            [1., 0., 0.],
            [0.14, 1., 0.003],
            [0.02, 0.35, 1.],
            [1., 1., 0.025],
            [1., 0.015, 1.],
            [0.02, 1., 1.],
            [-0.12, 1., 0.99],
            [1.; 3],
        ] {
            let mut last = [0.; 3];
            for i in -800..=800 {
                let peak = (i as f32 / 100.).exp2();
                let rgb = ray.map(|v| v * peak);
                let display = encode(rgb);
                if i <= 0 {
                    assert_eq!(display, color::clip_highlights(rgb).map(srgb_gamma));
                }
                for j in 0..3 {
                    for k in 0..3 {
                        if ray[j] <= ray[k] {
                            assert!(display[j] <= display[k]);
                        }
                    }
                    if ray[j] == 1. && i >= 0 {
                        assert_eq!(display[j], srgb_gamma(1.));
                    }
                    if i > -800 {
                        let step = display[j] - last[j];
                        assert!((-1e-6..=2. / 255.).contains(&step), "{ray:?} {i} {step}");
                    }
                }
                last = display;
            }
        }
        // A common scale alone would make every over-white red identical.
        // Independent channel clipping would collapse both stronger channels.
        let mut previous = 0.;
        for peak in [1.25, 2., 4., 8.] {
            let [r, g, b] = encode([peak, peak * 0.8, 0.]);
            assert!(r > g && g > b && b > previous);
            previous = b;
        }
        assert!(encode([2., 0., 0.])[1] < 0.3);
    }

    #[test]
    fn mixing_with_white_preserves_linear_hue() {
        for peak in [1.001, 1.5, 2., 4., 16.] {
            let [r, g, b] = encode([peak, 0.6 * peak, 0.2 * peak]).map(color::srgb_linearize);
            // Green starts exactly halfway between red and blue.
            assert!((g - 0.5 * (r + b)).abs() < 1e-6);
        }
    }
}
