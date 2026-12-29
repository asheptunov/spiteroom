//! Camera tone in scene light (#715).
use super::super::{camera, profile};
use rpe_core::{
    dcp::{ProfileId, ResolvedProfile},
    develop::uses_scene_camera_tone,
    CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, Profile, RenderParams, Renderer,
    V2Minor, WhiteBalance,
};

const BLOCK: usize = 32;

/// One row of flat patches in raw RGB, 0 to 1.
fn patches(colors: &[[f32; 3]], wb: [f32; 3]) -> DecodedRaw {
    let (width, height) = (BLOCK * colors.len(), BLOCK * 2);
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            (colors[x / BLOCK][x % 2 + y % 2] * 16383.).round() as u16
        })
        .collect();
    DecodedRaw {
        metadata: serde_json::from_value(serde_json::json!({
            "make":"Test","model":"Camera","orientation":"Normal","width":width,"height":height,
            "cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"iso":100,
            "black_levels":[0,0,0,0],"wb_coeffs":[wb[0],wb[1],wb[2],wb[1]]
        }))
        .unwrap(),
        width,
        height,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn setup(raw: &DecodedRaw, white: [f32; 3]) -> (CpuRenderer, DevelopSettings) {
    let id = ProfileId::from_sha256([7; 32]);
    let bound = ResolvedProfile::new(id, profile(), camera(white), raw).unwrap();
    let cpu = CpuRenderer {
        dcp: Some(bound.into()),
        ..Default::default()
    };
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.set_profile(Profile::Dcp(id));
    edit.dcp_camera_tone = true;
    edit.exposure = -cpu.calibration.base_exposure_ev;
    edit.sharpen.amount = 0.;
    edit.color_nr = 0.;
    (cpu, edit)
}

fn colors(cpu: &CpuRenderer, raw: &DecodedRaw, edit: &DevelopSettings) -> Vec<[u8; 3]> {
    let image = cpu.render(raw, edit, &RenderParams::full()).unwrap().image;
    (0..raw.width / BLOCK)
        .map(|i| {
            let k = (BLOCK * image.width + i * BLOCK + BLOCK / 2) * 4;
            [image.rgba[k], image.rgba[k + 1], image.rgba[k + 2]]
        })
        .collect()
}

fn spread(rgb: [u8; 3]) -> u8 {
    rgb.iter().max().unwrap() - rgb.iter().min().unwrap()
}

#[test]
fn only_v2_1_runs_camera_tone_in_scene_light() {
    let raw = patches(&[[0.02; 3], [0.2; 3], [0.6; 3]], [1.; 3]);
    let (cpu, edit) = setup(&raw, [1.; 3]);
    assert!(uses_scene_camera_tone(&edit));
    let saved = DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap();
    assert_eq!(saved, edit);

    let mut older = edit.clone();
    older.v2_minor = V2Minor::V2_0;
    assert!(!uses_scene_camera_tone(&older));
    let before = colors(&cpu, &raw, &older);
    assert_ne!(before, colors(&cpu, &raw, &edit));
    // Switching it off and on again must not change a saved photo.
    older.dcp_camera_tone = false;
    assert_ne!(colors(&cpu, &raw, &older), before);
    older.dcp_camera_tone = true;
    assert_eq!(colors(&cpu, &raw, &older), before);

    let mut cleared = edit.clone();
    cleared.set_profile(Profile::Camera);
    assert!(!cleared.dcp_camera_tone && !uses_scene_camera_tone(&cleared));
    let original = DevelopSettings {
        dcp_camera_tone: true,
        ..Default::default()
    };
    assert_eq!(original.process_version, ProcessVersion::V1);
    assert!(!uses_scene_camera_tone(&original));
}

#[test]
fn neutral_steps_get_brighter_and_stay_neutral() {
    let steps = [0.004, 0.01, 0.03, 0.08, 0.2, 0.4, 0.6, 0.8].map(|v| [v; 3]);
    let raw = patches(&steps, [1.; 3]);
    let (cpu, mut edit) = setup(&raw, [1.; 3]);
    for exposure in [-1., 0., 1.] {
        edit.exposure = exposure;
        let out = colors(&cpu, &raw, &edit);
        for rgb in &out {
            assert!(spread(*rgb) <= 1, "{exposure} EV: {rgb:?}");
        }
        for pair in out.windows(2) {
            assert!(
                pair[1][1] > pair[0][1] || pair[0][1] == 255,
                "{exposure} EV: {out:?}"
            );
        }
    }
}

#[test]
fn clipped_clouds_are_white_at_any_white_balance_and_a_red_light_stays_red() {
    // Green clips first in daylight, leaving red and blue too strong.
    let white = [0.5, 1., 0.6];
    let cloud = [0.8, 1., 0.94];
    let raw = patches(&[[0.1, 0.2, 0.12], cloud, [1., 0.1, 0.05]], [2., 1., 1.67]);
    let (cpu, mut edit) = setup(&raw, white);
    edit.exposure = 0.;
    // The cloud is not exactly neutral at the second white balance, so it keeps
    // a faint tint. It must never turn pink.
    for (balance, limit) in [
        (WhiteBalance::AsShot, 3),
        (
            WhiteBalance::Custom {
                temperature: 4500.,
                tint: 10.,
            },
            10,
        ),
    ] {
        edit.white_balance = balance;
        let out = colors(&cpu, &raw, &edit);
        assert!(spread(out[1]) <= limit, "{balance:?}: {out:?}");
        assert!(
            out[1][1].saturating_add(3) >= out[1][0].max(out[1][2]),
            "{balance:?}: {out:?}"
        );
        assert!(out[1][1] >= 230, "{balance:?}: {out:?}");
        assert!(out[2][0] > out[2][1] + 60, "{balance:?}: {out:?}");
    }
}

#[test]
fn black_is_measured_from_the_whole_photo_at_every_crop_and_size() {
    // Haze over the whole frame, with the darkest patch outside the crop.
    let raw = patches(
        &[[0.006; 3], [0.01; 3], [0.05; 3], [0.1, 0.06, 0.04]],
        [1.; 3],
    );
    let (cpu, edit) = setup(&raw, [1.; 3]);
    let full = cpu
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;
    let region = RenderParams {
        downsample: 1,
        region: Some((64, 16, 64, 32)),
    };
    let crop = cpu.render(&raw, &edit, &region).unwrap().image;
    for (row, pixels) in crop.rgba.chunks_exact(4 * crop.width).enumerate() {
        let start = ((16 + row) * full.width + 64) * 4;
        assert_eq!(pixels, &full.rgba[start..start + pixels.len()]);
    }
    let small = RenderParams {
        downsample: 4,
        region: None,
    };
    let preview = cpu.render(&raw, &edit, &small).unwrap().image;
    for i in 0..4 {
        let at = |image: &rpe_core::RenderedImage, block: usize| {
            let k = (block * image.width + i * block + block / 2) * 4;
            [image.rgba[k], image.rgba[k + 1], image.rgba[k + 2]]
        };
        assert_eq!(at(&preview, BLOCK / 4), at(&full, BLOCK));
    }
    // Without the dark patch black sits higher, so the same haze is darker.
    let mut other = patches(&[[0.01; 3], [0.01; 3], [0.05; 3], [0.1; 3]], [1.; 3]);
    other.metadata = raw.metadata.clone();
    assert!(colors(&cpu, &other, &edit)[1][1] < colors(&cpu, &raw, &edit)[1][1]);
}
