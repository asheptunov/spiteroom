use super::{camera, profile, table};
use rpe_core::{
    color::srgb_linearize,
    dcp::{ProfileId, ResolvedProfile},
    CpuRenderer, DecodedRaw, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams, Renderer,
};

const BLOCK: usize = 32;
const STEPS: [f32; 10] = [0.8, 0.9, 1., 1.1, 1.3, 1.5, 1.7, 1.9, 2.1, 2.5];

fn chart() -> DecodedRaw {
    let width = BLOCK * STEPS.len();
    let height = 4 * BLOCK;
    let mut samples = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let p = STEPS[x / BLOCK];
            let rgb = [[p; 3], [p, 0.75, 0.3], [0.6, 0.75, p], [0.6, p, 0.75]][y / BLOCK];
            samples.push((rgb[x % 2 + y % 2] * 16383. / 4.).round() as u16);
        }
    }
    DecodedRaw {
        metadata: serde_json::from_value(serde_json::json!({
            "make":"Test","model":"Camera","orientation":"Normal","width":width,"height":height,
            "cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,
            "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
        }))
        .unwrap(),
        width,
        height,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn renderer(raw: &DecodedRaw, with_table: bool) -> (CpuRenderer, DevelopSettings) {
    let mut p = profile();
    if with_table {
        p.look_table = Some(table(0.));
    }
    camera_renderer(raw, p)
}

fn camera_renderer(
    raw: &DecodedRaw,
    p: rpe_core::dcp::CameraProfile,
) -> (CpuRenderer, DevelopSettings) {
    let id = ProfileId::from_sha256([7; 32]);
    let mut input = camera([1.; 3]);
    input.baseline_exposure = raw.dng_baseline_ev;
    let profile = ResolvedProfile::new(id, p, input, raw).unwrap();
    let cpu = CpuRenderer {
        dcp: Some(profile.into()),
        ..Default::default()
    };
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.set_profile(Profile::Dcp(id));
    // V2.1 replaces the display curve that these tests describe.
    s.v2_minor = rpe_core::V2Minor::V2_0;
    s.dcp_camera_tone = true;
    s.exposure = 2. - cpu.calibration.base_exposure_ev;
    s.sharpen.amount = 0.;
    s.color_nr = 0.;
    (cpu, s)
}

#[test]
fn camera_tone_separates_bright_neutrals_without_dimming_colored_ramps() {
    let raw = chart();
    let (cpu, edit) = renderer(&raw, true);
    let (plain, _) = renderer(&raw, false);
    let params = RenderParams::full();
    let previous = DevelopSettings {
        dcp_highlights: false,
        ..edit.clone()
    };
    let old = cpu.render(&raw, &previous, &params).unwrap().image;
    let full = cpu.render(&raw, &edit, &params).unwrap().image;
    let bare = plain.render(&raw, &edit, &params).unwrap().image;
    for row in 0..4 {
        let mut last = 0.;
        for i in 0..STEPS.len() {
            let k = ((row * BLOCK + BLOCK / 2) * raw.width + i * BLOCK + BLOCK / 2) * 4;
            let rgb = &full.rgba[k..k + 3];
            for (&a, &b) in rgb.iter().zip(&bare.rgba[k..k + 3]) {
                assert!(a.abs_diff(b) <= 1);
            }
            let y = luminance(rgb);
            // Quantization can move Y by one display level.
            assert!(y + 0.009 >= last, "row {row}, step {i}: {last} -> {y}");
            if row == 0 {
                if i >= 3 {
                    assert_eq!(&old.rgba[k..k + 3], &[255; 3]);
                }
                assert_eq!(rgb, [rgb[0]; 3]);
                assert!(y > last);
            }
            last = y;
        }
    }
}

#[test]
fn negative_matrix_channel_cannot_turn_an_increasing_magenta_ray_black() {
    use rpe_core::color::{mat3_mul, WorkingSpace};
    let mut raw = chart();
    for (y, row) in raw.samples.chunks_exact_mut(raw.width).enumerate() {
        for (x, sample) in row.iter_mut().enumerate() {
            let p = STEPS[x / BLOCK] * 16383. / 4.;
            *sample = (p * [1., 0.01, 0.5][x % 2 + y % 2]).round() as u16;
        }
    }
    for look in [None, Some(table(0.)), Some(table(1.))] {
        let mut p = profile();
        p.look_table = look;
        p.primary.forward_matrix = Some(mat3_mul(
            &WorkingSpace::LinearProPhoto.to_xyz_matrix(),
            &[
                [1.22, -0.18, -0.04],
                [-0.10, 1.24, -0.14],
                [-0.08, -0.04, 1.12],
            ],
        ));
        let (cpu, edit) = camera_renderer(&raw, p);
        let image = cpu
            .render(&raw, &edit, &RenderParams::full())
            .unwrap()
            .image;
        let mut last = 0.;
        for i in 0..STEPS.len() {
            let k = (16 * raw.width + i * BLOCK + 16) * 4;
            let y = luminance(&image.rgba[k..k + 3]);
            assert!(y > 0.08 && y + 0.009 >= last, "step {i}: {last} -> {y}");
            last = y;
        }
    }
}

fn luminance(rgb: &[u8]) -> f32 {
    rgb.iter()
        .zip([0.2126, 0.7152, 0.0722])
        .map(|(&v, w)| srgb_linearize(f32::from(v) / 255.) * w)
        .sum()
}

#[test]
fn small_exposure_ticks_do_not_flash_blue_in_bright_yellows() {
    let mut raw = chart();
    for (y, row) in raw.samples.chunks_exact_mut(raw.width).enumerate() {
        for (x, sample) in row.iter_mut().enumerate() {
            let patch = if x < 16 {
                [0.50, 0.49, 0.005]
            } else {
                [0.49, 0.50, 0.005]
            };
            *sample = (patch[x % 2 + y % 2] * 16383_f32).round() as u16;
        }
    }
    let (cpu, mut edit) = renderer(&raw, true);
    let params = RenderParams::for_region(0, 0, 32, 16);
    let head = cpu
        .working_image_for_settings(&raw, &params, &edit, None)
        .unwrap();
    let mut prev = [0u8; 2];
    for step in -65..=80 {
        edit.exposure = step as f32 * 0.01;
        let frame = cpu.render_working(&head, &raw, &edit, None).unwrap();
        for (i, old) in prev.iter_mut().enumerate() {
            let blue = frame.rgba[(8 * frame.width + 8 + 16 * i) * 4 + 2];
            if step > -65 {
                assert!(blue.abs_diff(*old) <= 6, "step {step}: {old} -> {blue}");
            }
            *old = blue;
        }
    }
}

#[test]
fn profile_mapping_follows_local_adjustments_in_preview_and_zoom() {
    let raw = chart();
    let (cpu, mut edit) = renderer(&raw, true);
    let mut mask = Mask::from_geometry(MaskGeometry::raster_from_coverage(2, 2, &[0., 1., 0., 1.]));
    mask.adjustments.exposure = -0.5;
    edit.masks.push(mask);
    for (tone, preserve) in [(true, false), (false, false), (true, true), (false, true)] {
        edit.dcp_camera_tone = tone;
        edit.dcp_preserve_hue = preserve;
        let saved = DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap();
        for downsample in [1, 2] {
            let params = RenderParams {
                downsample,
                region: None,
            };
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let full = cpu.render(&raw, &edit, &params).unwrap().image;
            if preserve {
                let mut old = edit.clone();
                old.dcp_preserve_hue = false;
                let previous = cpu.render(&raw, &old, &params).unwrap().image;
                assert_eq!(full != previous, tone);
            }
            assert_eq!(cpu.render_working(&head, &raw, &saved, None).unwrap(), full);
            let region = RenderParams {
                downsample,
                region: Some((64, 32, 192, 64)),
            };
            let crop = cpu.render(&raw, &saved, &region).unwrap().image;
            for (row, pixels) in crop.rgba.chunks_exact(4 * crop.width).enumerate() {
                let start = ((32 / downsample + row) * full.width + 64 / downsample) * 4;
                assert_eq!(pixels, &full.rgba[start..start + pixels.len()]);
            }
        }
    }
}

#[path = "camera_boundary.rs"]
mod camera_boundary;

#[path = "mask_exposure.rs"]
mod mask_exposure;

#[path = "scene_tone.rs"]
mod scene_tone;
