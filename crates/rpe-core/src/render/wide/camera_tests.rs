use super::*;
use crate::render::tests::synth_raw;
use crate::test_support::plain_v2;

fn inspect(saturation: f32, vibrance: f32, test: impl FnOnce(&Pipeline<'_>)) {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(32, 24, 4095, [1.; 4], None, |_, _| 512);
    let mut settings = DevelopSettings {
        saturation,
        vibrance,
        ..Default::default()
    };
    plain_v2(&mut settings);
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &settings, None)
        .unwrap();
    let pipeline = Pipeline::prepare(&cpu, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    test(&pipeline);
}

fn y([r, g, b]: [f32; 3]) -> f32 {
    let [wr, _, wb] = color::SRGB_TO_XYZ_D65[1];
    g + wr * (r - g) + wb * (b - g)
}

#[test]
fn rising_exposure_tracks_signed_colors_continuously_across_both_cube_faces() {
    for (sat, vib) in [
        (0., 0.),
        (100., 0.),
        (-100., 0.),
        (0., 100.),
        (0., -100.),
        (50., 100.),
        (50., -100.),
    ] {
        inspect(sat, vib, |pipeline| {
            for color in [
                [1., 1., 0.],
                [1., 0.9, -0.1],
                [0., 1., 0.],
                [1., 0., 1.],
                [-0.07, 0.45, 1.],
                [0.04, 0.25, 0.13],
            ] {
                let mut previous = None;
                for i in -128..=768 {
                    let exposed = color.map(|v| v * (i as f32 / 128.).exp2());
                    let result = pipeline.map_camera_look(exposed).unwrap().linear_srgb;
                    assert!(result.iter().all(|v| (0.0..=1.).contains(v)));
                    if let Some(old) = previous {
                        assert!(y(result) >= y(old) - 1e-5, "{sat} {vib} {color:?} {i}");
                        for (a, b) in old.into_iter().zip(result) {
                            assert!(
                                (color::srgb_gamma(a) - color::srgb_gamma(b)).abs() * 255. < 9.,
                                "{sat} {vib} {color:?} {i}: {old:?} -> {result:?}"
                            );
                        }
                    }
                    previous = Some(result);
                }
            }
        });
    }
}

#[test]
fn neutral_axis_includes_true_black_and_a_resolved_toe() {
    for (sat, vib) in [(100., 100.), (-100., -100.), (0., 0.)] {
        inspect(sat, vib, |pipe| {
            let mut last = -1.;
            for gray in [
                0., 1e-7, 1e-6, 1e-5, 1e-4, 0.003, 0.1, 0.5, 1., 2., 10., 64.,
            ] {
                let rgb = pipe.map_camera_look([gray; 3]).unwrap().linear_srgb;
                assert!(
                    rgb.iter().all(|value| (value - rgb[1]).abs() < 2e-6),
                    "{gray}: {rgb:?}"
                );
                if gray == 0. {
                    assert_eq!(rgb, [0.; 3]);
                }
                assert!(y(rgb) > last, "{gray}: {rgb:?}");
                last = y(rgb);
            }
            assert!(last > 0.995);
            assert!(pipe.map_camera_look([f32::NAN, 0., 0.]).is_err());
        });
    }
}

#[test]
fn signed_curve_is_continuous_even_with_a_lifted_black_knot() {
    let curve = std::array::from_fn(|i| 0.1 + 0.9 * i as f32 / (TONE_LUT_SIZE - 1) as f32);
    for lut in [Some(&curve), None] {
        let black = channel(0., lut);
        assert!((black - channel(-1e-7, lut)).abs() < 2e-6);
        assert!(channel(-3., lut) < black && channel(-3., lut) > black - 0.035);
        assert!(channel(3., lut) > channel(1., lut));
    }
    assert!(linear(-0.02) < 0. && linear(1.1) > 1.);
}

#[test]
fn both_signs_of_user_chroma_keep_luminance_and_linear_hue() {
    let input = [0.2, 0.15, 0.12];
    let sample = |sat, vib| {
        let mut out = [0.; 3];
        inspect(sat, vib, |p| {
            out = p.map_camera_look(input).unwrap().linear_srgb
        });
        out
    };
    let reference = sample(0., 0.);
    let span = |c: [f32; 3]| c[0] - c[2];
    for (sat, vib) in [
        (100., 0.),
        (0., 100.),
        (-50., 0.),
        (0., -50.),
        (-100., 100.),
        (0., -100.),
    ] {
        let rgb = sample(sat, vib);
        assert!((y(rgb) - y(reference)).abs() < 1e-6);
        let cross = span(rgb) * (reference[0] - reference[1]) - span(reference) * (rgb[0] - rgb[1]);
        assert!(cross.abs() < 1e-6 && span(rgb) >= -1e-6);
        if sat < 0. || vib < 0. {
            assert!(span(rgb) < span(reference));
        } else {
            assert!(span(rgb) > span(reference));
        }
        if sat == -100. {
            assert!(span(rgb).abs() < 1e-6);
        }
    }
}

#[test]
fn both_face_limit_is_symmetric_and_safe_for_large_excursions() {
    assert_eq!(joint_extent(0., 0.), 0.);
    assert_eq!(joint_extent(0., 2.), 2.);
    let extent = joint_extent(1., 1.);
    assert!(extent > 1. && extent < 1.05);
    assert_eq!(joint_extent(1., 2.), joint_extent(2., 1.));
    assert!(joint_extent(1e60, 2e60).is_finite());
}

#[test]
fn both_trials_follow_the_saved_camera_vibrance_response() {
    for amount in [-50., 0., 50., 100.] {
        for smooth in [false, true] {
            let s = DevelopSettings {
                process_version: ProcessVersion::V2,
                v2_minor: crate::V2Minor::LATEST,
                vibrance: amount,
                smooth_vibrance: smooth,
                // Keep the adjustment active at zero Vibrance too.
                saturation: 10.,
                ..Default::default()
            };
            let c = ColorAdjust::from_settings(&s, 1., [1.; 4], &Calibration::default()).unwrap();
            let join = if amount == 100. { 0.32 } else { 0.16 };
            for fraction in [-0.05, 0., 0.001, 0.04, join - 1e-5, join, join + 1e-5, 1.] {
                let rgb = [0.5_f32, 0.5, 0.5 * fraction];
                let rest = 1. - ((rgb[0] - rgb[2]) / rgb[0]).clamp(0., 1.);
                let gain =
                    |weight: f32| ((1. + c.vibrance_coeff * weight) * c.saturation_factor).max(0.);
                let selected = c.vibrance_response(rest);
                let expected = if smooth && amount > 0. {
                    selected
                } else {
                    // The original signed trial limited the slope at full saturation.
                    rest * rest.max(0.008).powf(c.vibrance_weight - 1.)
                };
                assert_eq!(
                    chroma(&c, rgb).1,
                    gain(expected),
                    "{amount} {smooth} {fraction}"
                );
                assert_eq!(
                    chroma_gain(&c, rgb, 0.25),
                    gain(selected),
                    "{amount} {smooth} {fraction}"
                );
            }
        }
    }
}
