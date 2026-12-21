use crate::{color, AdaptiveToneVersion, DevelopSettings, ProcessVersion, Profile};

/// Select the transition once for the entire display pass. An Adaptive tone
/// edit can cross white even with Highlights and Shadows at zero, where no
/// scene mapping is needed, or only in the area covered by a mask.
pub(super) fn enabled(edit: &DevelopSettings) -> bool {
    edit.process_version == ProcessVersion::V2
        && edit.profile == Profile::Camera
        && (edit.smooth_camera_highlights
            || (edit.uses_adaptive_tone()
                && matches!(
                    edit.adaptive_tone_version,
                    AdaptiveToneVersion::LocalContrastV5
                        | AdaptiveToneVersion::LocalContrastV6
                        | AdaptiveToneVersion::LocalContrastV7
                        | AdaptiveToneVersion::FixedRecovery
                )))
}

/// Output of the built-in Camera shoulder, after any scene protection.
/// Pin the peak instead of suddenly reducing it when it passes white.
/// Fade chroma in the same encoded coordinates that feed the Camera LUT.
/// A linear-light lift would magnify tiny peak changes near the sRGB toe.
#[inline]
pub(super) fn encode(rgb: [f32; 3]) -> [f32; 3] {
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    let encoded = rgb.map(color::srgb_gamma);
    if peak <= 1.0 {
        return encoded;
    }

    // The stock shoulder tends to 0.599 + 1/2.096, about 0.08 above
    // white. Squaring gives zero initial wash and mixes at most ~1/4
    // white over that range, still bounded for alternate calibrations.
    let excess = peak - 1.0;
    let t = excess / (excess + 0.08);
    let wash = t * t;
    encoded.map(|v| v + (1.0 - v) * wash)
}

#[cfg(test)]
mod tests {
    use super::super::{tests::synth_raw, CpuRenderer, DevelopSettings, DisplayPipeline};
    use super::encode;
    use crate::color;

    const RAYS: [[f32; 3]; 11] = [
        [1., 0., 0.],
        [1., 0.12, 0.04],
        [1., 0.14, 0.055],
        [1., 0.16, 0.07],
        [0.06, 0.32, 1.],
        [0.09, 0.35, 1.],
        [0.12, 0.38, 1.],
        [0., 1., 0.],
        [1., 1., 0.3],
        [-0.12, 1., 0.99],
        [1.; 3],
    ];

    #[test]
    fn unchanged_below_white_and_continuous_across_it() {
        for ray in RAYS {
            let mut previous = [0.; 3];
            for i in 0..=1200 {
                let peak = i as f32 / 1000.;
                let rgb = ray.map(|v| v * peak);
                let display = encode(rgb);
                if i <= 1000 {
                    assert_eq!(display, color::clip_highlights(rgb).map(color::srgb_gamma));
                } else {
                    assert!(display.iter().copied().fold(0.0, f32::max) >= color::srgb_gamma(1.0));
                    for j in 0..3 {
                        assert!((display[j] - previous[j]).abs() <= 1. / 255.);
                    }
                }
                for j in 0..3 {
                    assert!((previous[j]..=1.).contains(&display[j]));
                }
                previous = display;
            }
        }
    }

    #[test]
    fn brighter_camera_rays_keep_their_brightness_through_the_look() {
        let raw = synth_raw(8, 8, 16383, [1.; 4], None, |_, _| 512);
        let cpu = CpuRenderer::default();
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        for h in [-100., -25., 0., 25., 100.] {
            settings.highlights = h;
            let pipeline = DisplayPipeline::new(&raw, &settings, &cpu).unwrap();
            for ray in RAYS {
                let mut previous = [0.; 3];
                for i in -800..=600 {
                    let exposure = (i as f32 / 100.).exp2();
                    let rgb = ray.map(|v| v * exposure);
                    let out = pipeline.adjust(pipeline.finish_linear(rgb, None));
                    let y = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    if i > -800 {
                        let step = out
                            .into_iter()
                            .zip(previous)
                            .map(|(a, b)| (a - b).abs())
                            .fold(0., f32::max);
                        assert!(
                            step < 5. / 255. && y(out) + 0.5 / 255. >= y(previous),
                            "H={h} ray={ray:?} at {i}: {previous:?} -> {out:?}"
                        );
                    }
                    previous = out;
                }
            }
        }
    }
}
