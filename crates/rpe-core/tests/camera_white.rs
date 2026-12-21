//! Synthetic Camera exposure ramps through the stock CPU renderer (#502).
use rpe_core::{
    color, test_support::XTRANS, CpuRenderer, DecodedRaw, DevelopSettings, ImageMetadata, Mask,
    MaskGeometry, Orientation, Profile, RenderParams, RenderedImage, Renderer,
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
        s.upgrade_process();
        s.smooth_camera_highlights = true;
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
    for upgrade in [false, true] {
        let mut s = DevelopSettings::default();
        if upgrade {
            s.upgrade_process();
        }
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
                if upgrade && profile == Profile::Camera && ev > 0. {
                    assert!(jump(&old_image, &new_image) > 20);
                } else {
                    assert!(
                        old_image.rgba == new_image.rgba,
                        "V2={upgrade} {profile:?} EV={ev}"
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
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.smooth_camera_highlights = true;
    settings.set_adaptive_tone(true);
    settings.exposure = 2.;
    settings.highlights = -25.;
    let params = RenderParams::full();
    let full = cpu.render(&raw, &settings, &params).unwrap().image;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.highlights = settings.highlights;
    settings.highlights = 0.;
    settings.masks.push(mask);
    let head = cpu
        .working_image_for_settings(&raw, &params, &settings, None)
        .unwrap();
    let masked = cpu.render_working(&head, &raw, &settings, None).unwrap();
    assert!(jump(&full, &masked) <= 1);
    settings.smooth_camera_highlights = false;
    let legacy = cpu.render_working(&head, &raw, &settings, None).unwrap();
    assert!(jump(&masked, &legacy) > 10);
}
