//! Synthetic Camera exposure ramps through the stock CPU renderer (#502).
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, test_support::XTRANS, AdaptiveToneVersion as Rev, CpuRenderer, DecodedRaw,
    DevelopSettings, ImageMetadata, Mask, MaskGeometry, Orientation, ProcessVersion, Profile,
    RenderParams, RenderedImage, Renderer,
};

const WIDTH: usize = 720;
const HEIGHT: usize = 72;

fn chart(pattern: &str) -> DecodedRaw {
    let matrix = [
        [0.74, -0.13, -0.09],
        [-0.49, 1.42, 0.09],
        [-0.07, 0.22, 0.61],
    ];
    let wb = [1.8, 1., 1.6, 1.];
    let white = 16383;
    let to_camera = color::invert3(&color::cam_to_srgb(&matrix)).unwrap();
    let strips = [[1., 0.14, 0.055], [0.09, 0.35, 1.], [1.; 3]]
        .map(|rgb| color::mat3_apply(&to_camera, rgb));
    let mut samples = Vec::with_capacity(WIDTH * HEIGHT);
    let period = if pattern.len() == 4 { 2 } else { 6 };
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let k = match pattern.as_bytes()[y % period * period + x % period] {
                b'R' => 0,
                b'G' => 1,
                b'B' => 2,
                _ => unreachable!(),
            };
            let level = 0.12 + 0.84 * x as f32 / (WIDTH - 1) as f32;
            let value = level * strips[y / 24][k] / wb[k];
            assert!(
                (0.0..1.0).contains(&value),
                "no sensor clipping on this chart"
            );
            samples.push((white as f32 * value).round() as u16);
        }
    }
    DecodedRaw {
        width: WIDTH,
        height: HEIGHT,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        metadata: ImageMetadata {
            make: "Synthetic".into(),
            model: "Exposure ramp".into(),
            lens: None,
            iso: Some(200),
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: WIDTH as u32,
            height: HEIGHT as u32,
            cfa_pattern: pattern.into(),
            cpp: 1,
            bits_per_sample: 14,
            white_level: white,
            black_levels: vec![0.; 4],
            wb_coeffs: wb,
            color_matrix: matrix,
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        },
    }
}

// Ignore transitions between the red, blue and gray strips.
fn jump(a: &RenderedImage, b: &RenderedImage) -> u8 {
    let scale = WIDTH / a.width;
    let mut worst = 0;
    for y in 0..a.height {
        if (8..16).contains(&(y * scale % 24)) {
            for x in 16 / scale..a.width - 16 / scale {
                let i = 4 * (y * a.width + x);
                for j in i..i + 3 {
                    worst = worst.max(a.rgba[j].abs_diff(b.rgba[j]));
                }
            }
        }
    }
    worst
}

#[test]
fn tiny_slider_steps_stay_continuous_at_camera_white() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        let raw = chart(cfa);
        let mut s = DevelopSettings::default();
        plain_v2(&mut s);
        assert!(s.smooth_camera_highlights);
        for downsample in [1, 3] {
            let p = RenderParams {
                downsample,
                ..Default::default()
            };
            let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
            for adaptive in [false, true] {
                s.set_adaptive_tone(adaptive);
                let render = |ev, h| {
                    let edit = DevelopSettings {
                        exposure: ev,
                        highlights: h,
                        ..s.clone()
                    };
                    cpu.render_working(&head, &raw, &edit, None).unwrap()
                };
                for h in [0., -25., -50., 25.] {
                    let baseline = render(2., h);
                    for (exposure, highlights) in [(2.01, h), (1.99, h), (2., h - 1.), (2., h + 1.)]
                    {
                        let delta = jump(&baseline, &render(exposure, highlights));
                        assert!(
                            delta <= 8,
                            "{cfa} ds={downsample} adaptive={adaptive} H{h} -> EV{exposure} H{highlights} jumped by {delta}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn only_explicit_v2_camera_edits_use_the_new_transition() {
    let cpu = CpuRenderer::default();
    let raw = chart("RGGB");
    let p = RenderParams {
        downsample: 3,
        ..Default::default()
    };
    for process_version in [ProcessVersion::V1, ProcessVersion::V2] {
        let mut s = DevelopSettings {
            process_version,
            ..Default::default()
        };
        let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
        for profile in Profile::ALL {
            s.set_profile(profile);
            for ev in [0., 2.] {
                s.exposure = ev;
                let old = s.to_json().unwrap();
                assert!(!old.contains("smooth_camera_highlights"));
                let mut opted_in = DevelopSettings::from_json(&old).unwrap();
                assert!(!opted_in.smooth_camera_highlights);
                opted_in.smooth_camera_highlights = true;
                let restored = DevelopSettings::from_json(&opted_in.to_json().unwrap()).unwrap();
                assert!(restored.smooth_camera_highlights);
                let old_image = cpu.render_working(&head, &raw, &s, None).unwrap();
                let new_image = cpu.render_working(&head, &raw, &restored, None).unwrap();
                if process_version == ProcessVersion::V2 && profile == Profile::Camera && ev > 0. {
                    assert!(jump(&old_image, &new_image) > 20);
                } else {
                    assert!(
                        old_image.rgba == new_image.rgba,
                        "{process_version:?} {profile:?} EV={ev}"
                    );
                }
            }
        }
    }
}

#[test]
fn masked_recovery_uses_the_same_transition_as_global_rendering() {
    let cpu = CpuRenderer::default();
    let raw = chart(XTRANS);
    let mut settings = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        ..Default::default()
    };
    settings.set_adaptive_tone(true);
    settings.exposure = 2.;
    // A mask of V2.2 is 1.2 times as strong as the global slider.
    settings.highlights = -30.;
    let params = RenderParams::full();
    let full = cpu.render(&raw, &settings, &params).unwrap().image;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.highlights = -25.;
    settings.highlights = 0.;
    settings.masks.push(mask);
    let head = cpu
        .working_image_for_settings(&raw, &params, &settings, None)
        .unwrap();
    let masked = cpu.render_working(&head, &raw, &settings, None).unwrap();
    assert!(jump(&full, &masked) <= 1);
    assert!(!settings.smooth_camera_highlights);
    settings.adaptive_tone_version = Rev::LocalContrastV4;
    let legacy = cpu.render_working(&head, &raw, &settings, None).unwrap();
    assert!(jump(&masked, &legacy) > 10);
}

#[test]
fn older_camera_edits_opt_in_only_while_a_new_adaptive_tone_is_active() {
    let raw = chart("RGGB");
    let cpu = CpuRenderer::default();
    let p = RenderParams {
        downsample: 3,
        ..Default::default()
    };
    let mut edit = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        ..Default::default()
    };
    assert!(!plain_v2(&mut edit));
    assert!(edit.set_slider("exposure", 2.));
    edit.set_profile(Profile::Linear);
    edit.set_profile(Profile::Camera);
    assert!(!edit.smooth_camera_highlights);
    let head = cpu
        .working_image_for_settings(&raw, &p, &edit, None)
        .unwrap();
    let render =
        |settings: &DevelopSettings| cpu.render_working(&head, &raw, settings, None).unwrap();
    let original = render(&edit);
    // No scene mapping is built when Highlights and Shadows are both zero.
    for revision in [
        Rev::Global,
        Rev::LocalContrast,
        Rev::LocalContrastV2,
        Rev::LocalContrastV3,
        Rev::LocalContrastV4,
    ] {
        let saved = DevelopSettings {
            adaptive_tone: true,
            adaptive_tone_version: revision,
            ..edit.clone()
        };
        let mut restored = DevelopSettings::from_json(&saved.to_json().unwrap()).unwrap();
        restored.set_adaptive_tone(true);
        assert_eq!(restored, saved);
        assert!(render(&restored) == original);
    }
    edit.set_adaptive_tone(true);
    assert_eq!(edit.adaptive_tone_version, Rev::LocalContrastV13);
    let saved = edit.to_json().unwrap();
    assert!(saved.contains("local_contrast_v13"));
    assert!(!saved.contains("smooth_camera_highlights"));
    let mut fresh = DevelopSettings::from_json(&saved).unwrap();
    let current = render(&fresh);
    let mut previous = fresh.clone();
    for revision in [
        Rev::LocalContrastV5,
        Rev::LocalContrastV6,
        Rev::LocalContrastV7,
    ] {
        previous.adaptive_tone_version = revision;
        previous.set_adaptive_tone(true);
        assert_eq!(previous.adaptive_tone_version, revision);
        assert!(render(&previous) == current);
    }
    assert!(jump(&current, &original) > 20);
    fresh.set_adaptive_tone(false);
    assert!(render(&fresh) == original);
    fresh.smooth_camera_highlights = true;
    assert!(render(&fresh) == current);
    fresh.set_adaptive_tone(true);
    fresh.set_adaptive_tone(false);
    assert!(render(&fresh) == current);
    edit.reset();
    assert!(!edit.smooth_camera_highlights);
    assert!(edit.uses_adaptive_tone());
}

#[test]
fn camera_shoulder_does_not_change_joint_recovery_on_other_profiles() {
    let raw = chart(XTRANS);
    let cpu = CpuRenderer::default();
    let p = RenderParams {
        downsample: 3,
        ..Default::default()
    };
    let mut edit = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        exposure: 2.,
        highlights: -25.,
        shadows: 80.,
        adaptive_tone: true,
        adaptive_tone_version: Rev::LocalContrastV4,
        ..Default::default()
    };
    let head = cpu
        .working_image_for_settings(&raw, &p, &edit, None)
        .unwrap();
    for profile in [Profile::Linear, Profile::Monochrome] {
        edit.set_profile(profile);
        // V4 through V7 share this joint response. V8 changes the gain
        // itself, independently of the Camera shoulder introduced in V5.
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let v7 = DevelopSettings {
            adaptive_tone_version: Rev::LocalContrastV7,
            ..edit.clone()
        };
        assert_eq!(render(&edit), render(&v7));
        let mut fresh = edit.clone();
        fresh.set_adaptive_tone(false);
        fresh.set_adaptive_tone(true);
        assert_eq!(fresh.adaptive_tone_version, Rev::LocalContrastV13);
        let expected = render(&fresh);
        fresh.smooth_camera_highlights = true;
        assert_eq!(render(&fresh), expected);
    }
}
