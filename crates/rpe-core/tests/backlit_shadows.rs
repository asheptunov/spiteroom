//! Scene-relative positive Shadows across a broad backlit ramp (#590).
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, render::viewport, test_support::XTRANS, AdaptiveToneVersion as Rev, CpuRenderer,
    DecodedRaw, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams, RenderedImage,
    Renderer,
};

const STEP: usize = 48;
const LEVELS: [u16; 12] = [
    0, 128, 128, 256, 512, 1024, 2048, 4096, 8192, 8192, 8192, 16383,
];

fn chart(cfa: &str) -> DecodedRaw {
    let (width, height) = (LEVELS.len() * STEP, 96);
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Test","model":"Backlit","orientation":"Normal","width":width,"height":height,
        "cfa_pattern":cfa,"bits_per_sample":14,"white_level":16383,
        "black_levels":vec![0.;cfa.len()],"wb_coeffs":[1,1,1,1],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width,
        height,
        metadata,
        samples: (0..width * height)
            .map(|i| LEVELS[(i % width) / STEP])
            .collect(),
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn edit() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    assert!(plain_v2(&mut s));
    // V2.2 has its own model, tested in `scene_balance/tests.rs`.
    s.v2_minor = rpe_core::V2Minor::V2_1;
    s.set_profile(Profile::Linear);
    s.set_adaptive_tone(true);
    assert_eq!(s.adaptive_tone_version, Rev::LocalContrastV13);
    s.sharpen.amount = 0.;
    s.color_nr = 0.;
    s
}

fn ramp(img: &RenderedImage) -> [u8; 12] {
    std::array::from_fn(|i| {
        img.rgba[4 * (img.width * (img.height / 2) + (2 * i + 1) * img.width / 24)]
    })
}

#[test]
fn bright_background_extends_the_lift_without_moving_highlights_or_existing_edits() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        let raw = chart(cfa);
        let mut current = edit();
        for fixed in [false, true] {
            assert!(current.set_fixed_recovery(fixed));
            for downsample in [1, 3, 6] {
                let params = RenderParams {
                    downsample,
                    region: None,
                };
                let head = cpu
                    .working_image_for_settings(&raw, &params, &current, None)
                    .unwrap();
                let draw = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
                let mut previous = current.clone();
                previous.adaptive_tone_version = Rev::LocalContrastV12;
                assert!(previous.set_fixed_recovery(fixed));
                for (h, s) in [
                    (0., 0.),
                    (-100., 100.),
                    (-100., 0.),
                    (60., 0.),
                    (-50., -60.),
                    (0., -100.),
                ] {
                    previous.shadows = s;
                    previous.highlights = h;
                    current.shadows = s;
                    current.highlights = h;
                    assert!(draw(&current) == draw(&previous), "{cfa} {fixed} {h} {s}");
                }
                current.highlights = 0.;
                previous.highlights = 0.;
                let mut last = ramp(&draw(&DevelopSettings {
                    shadows: 0.,
                    ..current.clone()
                }));
                for s in [25., 50., 75., 100.] {
                    previous.shadows = s;
                    current.shadows = s;
                    let before = draw(&previous);
                    let after = draw(&current);
                    let old = ramp(&before);
                    let new = ramp(&after);
                    assert_eq!(new[0], 0);
                    assert_eq!(&new[7..], &old[7..]);
                    assert!(new.windows(2).all(|w| w[0] <= w[1]), "{new:?}");
                    for x in 3..=5 {
                        assert!(new[x] > old[x] && new[x] > last[x], "{new:?} {old:?}");
                    }
                    if s == 100. {
                        assert!(new[4] >= old[4] + 14);
                        assert!(new[5] >= old[5] + 13);
                        let mut replay =
                            DevelopSettings::from_json(&previous.to_json().unwrap()).unwrap();
                        replay.set_adaptive_tone(true);
                        assert!(draw(&replay) == before);
                        replay.set_adaptive_tone(false);
                        replay.set_adaptive_tone(true);
                        assert!(replay.set_fixed_recovery(fixed));
                        assert!(draw(&replay) == after);
                    }
                    last = new;
                }
            }
        }
    }
}

#[test]
fn narrow_scene_keeps_its_lift_and_black_noise_does_not_move() {
    let cpu = CpuRenderer::default();
    let mut current = edit();
    current.shadows = 100.;
    let mut previous = current.clone();
    previous.adaptive_tone_version = Rev::LocalContrastV12;
    for cfa in ["RGGB", XTRANS] {
        let mut raw = chart(cfa);
        let draw = |raw: &DecodedRaw, s: &DevelopSettings| {
            cpu.render(raw, s, &RenderParams::full()).unwrap().image
        };
        for (i, v) in raw.samples.iter_mut().enumerate() {
            if i % raw.width < STEP {
                *v = (i * 13 % 10) as u16;
            }
        }
        let dark = draw(&raw, &current);
        let prior = draw(&raw, &previous);
        for y in 0..raw.height {
            let k = 4 * raw.width * y;
            assert_eq!(&dark.rgba[k..k + 128], &prior.rgba[k..k + 128]);
        }
        for v in &mut raw.samples {
            *v = (*v).clamp(128, 2048);
        }
        assert!(draw(&raw, &current) == draw(&raw, &previous));
    }
}

#[test]
fn split_mask_controls_match_fit_native_and_export() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        let raw = chart(cfa);
        let mut s = edit();
        s.set_profile(Profile::Camera);
        s.luma_nr = 30.;
        s.color_nr = 25.;
        for (h, b) in [(0., 50.), (-35., 100.), (25., 75.)] {
            s.highlights = h;
            s.shadows = b;
            let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                min: [0.; 2],
                max: [1.; 2],
                feather: 0.,
            });
            mask.adjustments.highlights = h;
            mask.adjustments.shadows = b;
            mask.opacity = 0.5;
            let local = DevelopSettings {
                highlights: h / 2.,
                shadows: b / 2.,
                masks: vec![mask],
                ..s.clone()
            };
            let window = (134, 29, 203, 46);
            for params in [RenderParams::for_max_dim(&raw, 96), RenderParams::full()] {
                let expected = cpu.render(&raw, &s, &params).unwrap().image;
                let head = cpu
                    .working_image_for_settings(&raw, &params, &local, None)
                    .unwrap();
                assert!(cpu.render_working(&head, &raw, &local, None).unwrap() == expected);
                if params.downsample == 1 {
                    let p = viewport::params(&raw, &local, window).unwrap();
                    let patch = cpu
                        .working_image_for_settings(&raw, &p, &local, None)
                        .unwrap();
                    let out = viewport::render_checked(&cpu, &patch, &raw, &local, window, None)
                        .unwrap()
                        .unwrap();
                    for (row, bytes) in out.rgba.chunks_exact(out.width * 4).enumerate() {
                        let start = ((row + window.1) * expected.width + window.0) * 4;
                        assert!(bytes == &expected.rgba[start..start + bytes.len()]);
                    }
                }
            }
        }
    }
}
