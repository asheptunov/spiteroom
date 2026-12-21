//! A neutral patch in the displayed image should leave the edit alone.
//! Cast corrections must operate in the same units as the renderer.
use super::*;

fn cameras() -> [DecodedRaw; 2] {
    [
        [
            [0.74, -0.13, -0.09],
            [-0.49, 1.42, 0.09],
            [-0.07, 0.22, 0.61],
        ],
        [
            [0.86, -0.20, -0.10],
            [-0.34, 1.25, 0.16],
            [-0.04, 0.14, 0.70],
        ],
    ]
    .map(|matrix| {
        let mut raw = synth_raw(4, 4, 4095, [1.9, 1., 1.65, 1.], None, |_, _| 1000);
        raw.metadata.color_matrix = matrix;
        raw
    })
}

fn custom(temperature: f32, tint: f32) -> WhiteBalance {
    WhiteBalance::Custom { temperature, tint }
}

fn pick(
    c: &Calibration,
    raw: &DecodedRaw,
    white_balance: WhiteBalance,
    rgb: [f32; 3],
) -> Option<WhiteBalance> {
    let [r, g, b, _] = raw.metadata.wb_coeffs;
    c.pick_white_balance(
        &raw.metadata.color_matrix,
        [r, g, b],
        &DevelopSettings {
            white_balance,
            ..Default::default()
        },
        rgb,
    )
}

fn sliders(wb: WhiteBalance, label: WhiteBalance) -> [f32; 2] {
    let setting = if wb == WhiteBalance::AsShot {
        label
    } else {
        wb
    };
    let WhiteBalance::Custom { temperature, tint } = setting else {
        panic!("missing label")
    };
    [1e6 / temperature, tint]
}

#[test]
fn neutral_sample_preserves_mode_and_exact_values() {
    let c = Calibration::default();
    for raw in cameras() {
        let (t0, tint0) = raw.as_shot_temp_tint();
        let (t, tint) = c.as_shot_wb_label(t0, tint0);
        let label = custom(t, tint);
        for start in [
            WhiteBalance::AsShot,
            label,
            custom(5500., 5.),
            custom(5173.42, -11.23),
            custom(2000., -150.),
            custom(2000., 150.),
            custom(50000., -150.),
            custom(50000., 150.),
        ] {
            let pick = |rgb| pick(&c, &raw, start, rgb);
            assert_eq!(pick([2.71; 3]), Some(start));
            for d in [-0.000001, 0.000001] {
                let picked = pick([1. + d, 1., 1. - d]).unwrap();
                let before = sliders(start, label);
                let after = sliders(picked, label);
                assert!(
                    (before[0] - after[0]).abs() < 0.05 && (before[1] - after[1]).abs() < 0.05,
                    "{start:?} jumped to {picked:?}"
                );
            }
        }
    }
}

#[test]
fn cast_correction_inverts_the_renderers_relative_gain() {
    for c in [
        Calibration::default(),
        Calibration {
            wb_temp_gain: 0.76,
            wb_tint_gain: 1.17,
            wb_temp_bias_mired: 16.,
            wb_tint_bias: 10.,
            ..Default::default()
        },
    ] {
        for raw in cameras() {
            let gains = |white_balance| {
                effective_wb(
                    &raw,
                    &DevelopSettings {
                        white_balance,
                        ..Default::default()
                    },
                    &c,
                    None,
                    None,
                )
            };
            let (t0, tint0) = raw.as_shot_temp_tint();
            let (t, tint) = c.as_shot_wb_label(t0, tint0);
            let label = custom(t, tint);
            for start in [
                WhiteBalance::AsShot,
                label,
                custom(5500., 5.),
                custom(4700., -28.),
            ] {
                for end in [custom(4200., 35.), custom(6900., -19.)] {
                    // Simulate a neutral patch seen through the current WB
                    // that would become gray at the requested endpoint.
                    let from = gains(start);
                    let to = gains(end);
                    let rgb = std::array::from_fn(|i| from[i] / to[i]);
                    let picked = pick(&c, &raw, start, rgb).unwrap();
                    let [m, t] = sliders(picked, label);
                    let [m_goal, t_goal] = sliders(end, label);
                    assert!(
                        (m_goal - m).abs() < 0.1 && (t_goal - t).abs() < 0.1,
                        "{start:?} -> {end:?} gave {picked:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn invalid_samples_are_rejected_and_large_casts_stay_in_range() {
    let c = Calibration::default();
    for raw in cameras() {
        let pick = |rgb| pick(&c, &raw, custom(5500., 5.), rgb);
        for rgb in [
            [0.; 3],
            [1., f32::NAN, 1.],
            [1., 1., f32::INFINITY],
            [-1., 1., 1.],
        ] {
            assert_eq!(pick(rgb), None);
        }
        for rgb in [
            [0.002, 1., 1.],
            [1., 0.002, 1.],
            [1., 1., 0.002],
            [0.002, 1., 0.002],
        ] {
            let Some(WhiteBalance::Custom { temperature, tint }) = pick(rgb) else {
                panic!("cast was ignored")
            };
            assert!((2000.0..=50000.0).contains(&temperature));
            assert!((-150.0..=150.0).contains(&tint));
        }
    }
}

#[test]
fn warm_and_green_samples_cool_and_add_magenta() {
    let c = Calibration::default();
    for raw in cameras() {
        let pick = |rgb| {
            let start = custom(5500., 5.);
            sliders(pick(&c, &raw, start, rgb).unwrap(), start)
        };
        let [m, t] = pick([1.; 3]);
        assert!(pick([1.15, 1., 0.9])[0] > m);
        assert!(pick([0.9, 1., 1.15])[0] < m);
        assert!(pick([1., 1.1, 1.])[1] > t);
        assert!(pick([1., 0.9, 1.])[1] < t);
    }
}

#[test]
fn picker_neutralizes_a_rendered_linear_patch() {
    let c = Calibration::default();
    for mut raw in cameras() {
        // The neutral surface sends the same white-balanced value to all
        // three camera channels at the as-shot setting.
        for (i, sample) in raw.samples.iter_mut().enumerate() {
            let channel = i % 2 + (i / raw.width) % 2;
            *sample = (900. / raw.metadata.wb_coeffs[channel]).round() as u16;
        }
        for wide in [false, true] {
            let settings = |white_balance| {
                let mut settings = DevelopSettings {
                    white_balance,
                    profile: Profile::Linear,
                    color_nr: 0.,
                    ..Default::default()
                };
                if wide {
                    settings.upgrade_process();
                    assert!(settings.set_working_space(color::WorkingSpace::LinearProPhoto));
                }
                settings
            };
            let patch = |white_balance| {
                let image = render(&raw, &settings(white_balance), &RenderParams::full()).image;
                let pixel = 4 * (image.width + 1);
                let rgb: [u8; 3] = image.rgba[pixel..pixel + 3].try_into().unwrap();
                rgb
            };
            let (t, tint) = raw.as_shot_temp_tint();
            let (t, tint) = c.as_shot_wb_label(t, tint);
            for start in [custom(t * 1.1, tint - 6.), custom(t * 0.9, tint + 6.)] {
                let rgb = patch(start);
                let sample = rgb.map(|v| color::srgb_linearize(v as f32 / 255.));
                let [r, g, b, _] = raw.metadata.wb_coeffs;
                let picked = c
                    .pick_white_balance(
                        &raw.metadata.color_matrix,
                        [r, g, b],
                        &settings(start),
                        sample,
                    )
                    .unwrap();
                let after = patch(picked);
                let spread = |v: [u8; 3]| v.iter().max().unwrap() - v.iter().min().unwrap();
                assert!(
                    spread(rgb) > 3 && spread(after) <= 2,
                    "wide={wide} {start:?} {rgb:?} -> {picked:?} {after:?}"
                );
            }
        }
    }
}
