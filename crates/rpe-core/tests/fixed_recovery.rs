//! Synthetic bright colors, including an X-Trans plateau with a clipped green.
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, develop::uses_fixed_recovery, render::viewport, test_support::XTRANS,
    AdaptiveToneVersion as Rev, CpuRenderer, DecodedRaw, DevelopSettings, Mask, MaskGeometry,
    ProcessVersion, Profile, RenderParams, RenderedImage, Renderer,
};

fn adaptive() -> DevelopSettings {
    let mut edit = DevelopSettings::default();
    assert!(plain_v2(&mut edit));
    edit.set_adaptive_tone(true);
    assert_eq!(edit.adaptive_tone_version, Rev::LocalContrastV13);
    edit
}

#[test]
fn repair_is_explicit_and_only_available_for_current_adaptive_tone() {
    let mut edit = DevelopSettings::default();
    assert!(!edit.set_fixed_recovery(true));
    plain_v2(&mut edit);
    assert!(!edit.set_fixed_recovery(true));
    edit.set_adaptive_tone(true);
    for version in [
        Rev::Global,
        Rev::LocalContrast,
        Rev::LocalContrastV2,
        Rev::LocalContrastV3,
        Rev::LocalContrastV4,
        Rev::LocalContrastV5,
        Rev::LocalContrastV6,
    ] {
        let mut earlier = edit.clone();
        earlier.adaptive_tone_version = version;
        let saved = earlier.to_json().unwrap();
        for value in [false, true] {
            assert!(!earlier.set_fixed_recovery(value));
            assert_eq!(earlier.to_json().unwrap(), saved);
        }
    }
    let original = edit.to_json().unwrap();
    assert!(edit.set_fixed_recovery(false));
    assert!(!uses_fixed_recovery(&edit));
    assert_eq!(edit.to_json().unwrap(), original);
    assert!(edit.set_fixed_recovery(true));
    let saved = edit.to_json().unwrap();
    assert!(saved.contains("\"adaptive_tone_version\":\"fixed_recovery_v13\""));
    let mut replay = DevelopSettings::from_json(&saved).unwrap();
    assert_eq!(edit, replay);
    assert!(replay.set_fixed_recovery(true));
    replay.set_adaptive_tone(true);
    assert!(replay.set_slider("exposure", 0.5));
    assert!(uses_fixed_recovery(&replay));
    assert!(edit.set_fixed_recovery(false));
    assert_eq!(edit.to_json().unwrap(), original);
    for disabled in [true, false] {
        let mut bad = replay.clone();
        if disabled {
            bad.adaptive_tone = false;
        } else {
            bad.process_version = ProcessVersion::V1;
        }
        assert!(!uses_fixed_recovery(&bad));
        assert!(!bad.set_fixed_recovery(false));
        assert!(bad.to_json().is_err());
        assert!(DevelopSettings::from_json(&serde_json::to_string(&bad).unwrap()).is_err());
    }
    replay.reset();
    assert_eq!(replay.adaptive_tone_version, Rev::FixedRecoveryV13);
    edit.set_fixed_recovery(true);
    edit.set_adaptive_tone(false);
    assert_eq!(edit.adaptive_tone_version, Rev::Global);
    edit.set_adaptive_tone(true);
    assert_eq!(edit.to_json().unwrap(), original);
}

#[test]
fn changing_cast_correction_preserves_the_saved_tone_family() {
    for (normal, fixed, tag) in [
        (Rev::LocalContrastV7, Rev::FixedRecovery, "fixed_recovery"),
        (
            Rev::LocalContrastV8,
            Rev::FixedRecoveryV8,
            "fixed_recovery_v8",
        ),
        (
            Rev::LocalContrastV9,
            Rev::FixedRecoveryV9,
            "fixed_recovery_v9",
        ),
        (
            Rev::LocalContrastV10,
            Rev::FixedRecoveryV10,
            "fixed_recovery_v10",
        ),
        (
            Rev::LocalContrastV11,
            Rev::FixedRecoveryV11,
            "fixed_recovery_v11",
        ),
        (
            Rev::LocalContrastV12,
            Rev::FixedRecoveryV12,
            "fixed_recovery_v12",
        ),
        (
            Rev::LocalContrastV13,
            Rev::FixedRecoveryV13,
            "fixed_recovery_v13",
        ),
    ] {
        let mut edit = adaptive();
        edit.adaptive_tone_version = normal;
        let original = edit.to_json().unwrap();
        edit.set_adaptive_tone(true);
        assert!(edit.set_fixed_recovery(true));
        assert_eq!(edit.adaptive_tone_version, fixed);
        let saved = edit.to_json().unwrap();
        assert!(saved.contains(&format!("\"adaptive_tone_version\":\"{tag}\"")));
        let mut replay = DevelopSettings::from_json(&saved).unwrap();
        replay.set_adaptive_tone(true);
        assert!(uses_fixed_recovery(&replay));
        assert_eq!(replay, edit);
        assert!(replay.set_fixed_recovery(false));
        assert_eq!(replay.to_json().unwrap(), original);
        replay.set_adaptive_tone(false);
        replay.set_adaptive_tone(true);
        assert_eq!(replay.adaptive_tone_version, Rev::LocalContrastV13);
    }
}

fn chart(cfa: &str, w: usize, h: usize, signal: impl Fn(usize) -> [f32; 3]) -> DecodedRaw {
    chart_2d(cfa, w, h, |x, _| signal(x))
}

fn chart_2d(
    cfa: &str,
    w: usize,
    h: usize,
    signal: impl Fn(usize, usize) -> [f32; 3],
) -> DecodedRaw {
    let n = if cfa == XTRANS { 6 } else { 2 };
    let metadata = serde_json::from_value(serde_json::json!({
        "make": "Synthetic", "model": "Bright samples", "iso": 100, "orientation": "Normal",
        "width": w, "height": h, "cfa_pattern": cfa, "bits_per_sample": 14,
        "white_level": 16383, "black_levels": vec![0.; n*n], "wb_coeffs": [2.,1.,2.,1.],
        "color_matrix": color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let c = match cfa.as_bytes()[y % n * n + x % n] {
                b'R' => 0,
                b'G' => 1,
                _ => 2,
            };
            (16383. * signal(x, y)[c]).round() as u16
        })
        .collect();
    DecodedRaw {
        metadata,
        width: w,
        height: h,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn sample(frame: &RenderedImage, x: usize, y: usize) -> [u8; 3] {
    let i = 4 * (y * frame.width + x);
    std::array::from_fn(|c| frame.rgba[i + c])
}

fn luma([r, g, b]: [u8; 3]) -> f32 {
    0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
}

#[test]
fn proportional_mask_edits_match_the_global_controls_in_both_cast_modes() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let mut raw = chart(pattern, 240, 72, |x| {
            let v = if x < 48 {
                0.006
            } else if x >= 192 {
                0.6
            } else if x % 12 < 6 {
                0.18
            } else {
                0.12
            };
            [v; 3]
        });
        raw.dng_baseline_ev = Some(2.);
        let mut edit = adaptive();
        edit.exposure = -2.;
        for downsample in [1, 3] {
            let params = RenderParams {
                downsample,
                region: None,
            };
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            for fixed in [false, true] {
                assert!(edit.set_fixed_recovery(fixed));
                for (h, s) in [
                    (-100., 42.),
                    (0., 100.),
                    (-100., 0.),
                    (50., 100.),
                    (-100., -60.),
                ] {
                    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                        min: [0.; 2],
                        max: [1.; 2],
                        feather: 0.,
                    });
                    mask.components[0].anchor = Some(Default::default());
                    mask.adjustments.highlights = h;
                    mask.adjustments.shadows = s;
                    mask.opacity = 0.5;
                    let local = DevelopSettings {
                        masks: vec![mask],
                        ..edit.clone()
                    };
                    let global = DevelopSettings {
                        // A mask is 1.2 times as strong.
                        highlights: h * 0.6,
                        shadows: s * 0.6,
                        ..edit.clone()
                    };
                    let expected = cpu.render(&raw, &global, &params).unwrap().image;
                    let actual = cpu.render_working(&head, &raw, &local, None).unwrap();
                    assert!(actual == expected, "{pattern} {downsample} {fixed} {h} {s}");
                }
            }
        }
    }
}

#[test]
fn reducing_highlights_does_not_brighten_a_repaired_plateau() {
    let raw = chart(XTRANS, 72, 48, |x| {
        if x < 18 {
            [0.4; 3]
        } else {
            [0.875, 1., 0.875]
        }
    });
    let cpu = CpuRenderer::default();
    let mut edit = adaptive();
    edit.sharpen.amount = 0.;
    edit.color_nr = 0.;
    for ds in [1, 3] {
        let params = RenderParams {
            downsample: ds,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &params, &edit, None)
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        for (profile, exposure) in [(Profile::Camera, -2.), (Profile::Linear, -1.)] {
            edit.set_profile(profile);
            edit.exposure = exposure;
            for shadows in [-100., 0., 100.] {
                edit.shadows = shadows;
                let pixel = |s: &DevelopSettings| sample(&render(s), 48 / ds, 24 / ds);
                edit.highlights = -25.;
                let before = pixel(&edit);
                edit.highlights = -50.;
                if shadows == -100. {
                    assert!(luma(pixel(&edit)) - luma(before) > 3.);
                }
                edit.highlights = -100.;
                let old_full = render(&edit);
                assert!(edit.set_fixed_recovery(true));
                assert!(render(&edit) == old_full);
                let mut previous = 0.;
                for h in [-100., -75., -50., -25., -1., -0.01, 0., 0.01, 1., 25., 100.] {
                    edit.highlights = h;
                    let rgb = pixel(&edit);
                    assert!(luma(rgb) + 1. >= previous, "{ds} {shadows} {h} {rgb:?}");
                    assert!(rgb.iter().max().unwrap() - rgb.iter().min().unwrap() <= 2);
                    previous = luma(rgb);
                }
                assert!(edit.set_fixed_recovery(false));
                edit.highlights = -25.;
                assert_eq!(pixel(&edit), before);
            }
        }
    }
}

#[test]
fn ai_plate_uses_raw_clipping_evidence_for_preview_and_export() {
    use rpe_core::render::AiPlate;

    let raw = chart(XTRANS, 72, 48, |_| [0.875, 1., 0.875]);
    let cpu = CpuRenderer::default();
    let mut edit = adaptive();
    edit.set_profile(Profile::Linear);
    edit.exposure = -2.;
    edit.ai_denoise.enabled = true;
    edit.ai_denoise.amount = 100.;
    let params = RenderParams::full();
    let mut head = cpu
        .working_image_for_settings(&raw, &params, &edit, None)
        .unwrap();
    // The AI result alone would show no evidence of clipped green.
    let plate = AiPlate::new(72, 48, vec![[45000, 54000, 45000]; 72 * 48]).unwrap();
    assert!(cpu.set_ai_plate(&mut head, Some(plate.clone())));
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let baseline = render(&edit);
    let [r, g, _] = sample(&baseline, 36, 24);
    assert!(r > g + 10);
    assert!(edit.set_fixed_recovery(true));
    let repaired = render(&edit);
    let [r, g, b] = sample(&repaired, 36, 24);
    assert!(r.abs_diff(g) <= 1 && g.abs_diff(b) <= 1);
    assert!(
        cpu.render_with_ai_plate(&raw, &edit, &params, Some(plate))
            .unwrap()
            .image
            == repaired
    );
    assert!(edit.set_fixed_recovery(false));
    assert!(render(&edit) == baseline);
}

#[test]
fn genuine_colors_without_recovery_evidence_keep_the_same_tone() {
    let cpu = CpuRenderer::default();
    let mut edit = adaptive();
    edit.smooth_camera_highlights = false;
    for color in [[1., 0.12, 0.06], [0.35, 0.78, 0.42]] {
        let raw = chart(XTRANS, 72, 48, |_| color);
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        for version in [
            Rev::LocalContrastV7,
            Rev::LocalContrastV8,
            Rev::LocalContrastV9,
            Rev::LocalContrastV10,
            Rev::LocalContrastV11,
            Rev::LocalContrastV12,
            Rev::LocalContrastV13,
        ] {
            edit.adaptive_tone_version = version;
            for h in [-75., 0., 75.] {
                edit.highlights = h;
                let expected = render(&edit);
                assert!(edit.set_fixed_recovery(true));
                assert!(render(&edit) == expected);
                assert!(edit.set_fixed_recovery(false));
            }
        }
    }
}

#[test]
fn repair_is_global_through_mask_feathers_and_cancelling_adjustments() {
    let cpu = CpuRenderer::default();
    for pattern in [XTRANS, "RGGB"] {
        let raw = chart(pattern, 360, 120, |x| {
            if pattern == "RGGB" {
                return [1.; 3];
            }
            let t = 0.65 + 0.25 * x as f32 / 360.;
            [t, 1., t]
        });
        let mut edit = adaptive();
        edit.exposure = -2.;
        edit.sharpen.amount = 0.;
        edit.luma_nr = 35.;
        edit.set_edge_demosaic(true);
        let geometry = MaskGeometry::Linear {
            start: [0.3, 0.5],
            end: [0.6, 0.5],
        };
        let mut mask = Mask::from_geometry(geometry);
        mask.adjustments.highlights = -60.;
        let mut opposite = mask.clone();
        opposite.adjustments.highlights = 60.;
        for ds in [1, 3] {
            let params = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            let original = render(&edit);
            let mut fixed = edit.clone();
            assert!(fixed.set_fixed_recovery(true));
            let base = render(&fixed);
            assert!(base != original);
            // A mask is 1.2 times as strong.
            fixed.highlights = -72.;
            let full = render(&fixed);
            fixed.highlights = 0.;
            fixed.masks.push(mask.clone());
            let masked = render(&fixed);
            let y = 60 / ds;
            for (x, expected) in [(60 / ds, &base), (288 / ds, &full)] {
                assert_eq!(sample(&masked, x, y), sample(expected, x, y));
            }
            if ds == 1 {
                let window = (43, 31, 267, 57);
                let p = viewport::params(&raw, &fixed, window).unwrap();
                let patch = cpu
                    .working_image_for_settings(&raw, &p, &fixed, None)
                    .unwrap();
                let out = viewport::render_checked(&cpu, &patch, &raw, &fixed, window, None)
                    .unwrap()
                    .unwrap();
                for row in 0..out.height {
                    let i = 4 * ((window.1 + row) * masked.width + window.0);
                    let stride = 4 * out.width;
                    assert_eq!(
                        &masked.rgba[i..i + stride],
                        &out.rgba[row * stride..(row + 1) * stride]
                    );
                }
                assert!(cpu.render(&raw, &fixed, &params).unwrap().image == masked);
            }
            fixed.masks.push(opposite.clone());
            assert!(render(&fixed) == base);
            assert!(render(&edit) == original);
        }
    }
}

#[test]
fn clipped_whites_do_not_borrow_colors_across_an_ambiguous_edge() {
    // The surviving channels match the neighbor in ratio, but the lost
    // red would be overestimated. One sensor code must not flip the hue.
    let cpu = CpuRenderer::default();
    let near = 16382. / 16383.;
    let matrix = [[1.9, -0.7, -0.2], [-0.4, 1.5, -0.1], [-0.1, -0.35, 1.45]];
    let mut edit = adaptive();
    edit.set_profile(Profile::Camera);
    edit.sharpen.amount = 0.;
    edit.color_nr = 0.;
    for pattern in ["RGGB", XTRANS] {
        for (inside, outside, wb) in [
            ([1., 0.8, 0.4], [0.9, 0.25, 0.125], 1.),
            ([near, 0.8, 0.4], [0.9, 0.25, 0.125], 1.),
            ([1., 1., 0.5], [0.9, 0.4, 0.15], 2.),
            ([1., near, 0.5], [0.9, 0.4, 0.15], 2.),
        ] {
            let mut raw = chart_2d(pattern, 144, 144, |x, y| {
                if (54..90).contains(&x) && (54..90).contains(&y) {
                    inside
                } else {
                    outside
                }
            });
            raw.metadata.wb_coeffs = [wb, 1., wb, 1.];
            raw.metadata.color_matrix = color::mat3_mul(
                &color::invert3(&matrix).unwrap(),
                &raw.metadata.color_matrix,
            );
            for ds in [1, 3, 6] {
                let params = RenderParams {
                    downsample: ds,
                    region: None,
                };
                let head = cpu
                    .working_image_for_settings(&raw, &params, &edit, None)
                    .unwrap();
                let center = |s: &DevelopSettings| {
                    sample(
                        &cpu.render_working(&head, &raw, s, None).unwrap(),
                        72 / ds,
                        72 / ds,
                    )
                };
                let reference = center(&edit);
                assert!(edit.set_fixed_recovery(true));
                assert_eq!(center(&edit), reference, "{pattern} {ds} {inside:?}");
                assert!(edit.set_fixed_recovery(false));
            }
        }
    }
}
