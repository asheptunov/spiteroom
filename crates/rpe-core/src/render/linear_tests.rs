use super::*;
use crate::color::WorkingSpace::{LinearProPhoto, LinearSrgb};
use crate::develop::{
    BrushStroke, LocalAdjustments, MaskGeometry, RangeChannel, RangeMask, StrokePoint,
};
use crate::render::tests::synth_raw;
use crate::test_support::plain_v2;

fn source() -> DecodedRaw {
    let mut raw = synth_raw(192, 128, 4095, [1.; 4], None, |x, y| {
        let plane = x % 2 + y % 2;
        let signal = 120 + 16 * x + 3 * y;
        ((signal * [65, 100, 80][plane] / 100 + (x * 3 + y * 7) % 43) as u16).min(4095)
    });
    // A sensor with native sRGB primaries makes headroom tests explicit.
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw
}
fn settings() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    plain_v2(&mut s);
    s.set_profile(Profile::Linear);
    assert!(s.set_working_space(LinearProPhoto));
    s.color_nr = 0.;
    s.sharpen.amount = 0.;
    s
}
fn full(adjustments: LocalAdjustments) -> Mask {
    let mut m = Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![BrushStroke {
            points: vec![StrokePoint {
                pos: [0.5, 0.5],
                pressure: 1.,
            }],
            size: 2.,
            feather: 0.,
            flow: 1.,
            density: 1.,
            erase: false,
            auto_mask: false,
        }],
    });
    m.adjustments = adjustments;
    m
}
fn image(cpu: &CpuRenderer, raw: &DecodedRaw, s: &DevelopSettings) -> RenderedImage {
    cpu.render(raw, s, &RenderParams::full()).unwrap().image
}

#[test]
fn signed_colors_survive_until_desaturation_and_output() {
    let raw = source();
    let cpu = CpuRenderer::default();
    let mut s = settings();
    s.saturation = -50.;
    let mut head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    head.cam[0] = [-0.12, 0.4, 0.5];
    head.cam[1] = [-0.02, 0.4, 0.5];
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap().rgba;
    let wide = render(&s);
    assert!(wide[0] > 0 && wide[4] > wide[0] + 5, "{:?}", &wide[..8]);
    s.set_working_space(LinearSrgb);
    let standard = render(&s);
    assert_eq!(standard[..4], standard[4..8]);

    s.set_working_space(LinearProPhoto);
    s.saturation = 0.;
    s.masks.push(full(LocalAdjustments {
        saturation: -50.,
        ..Default::default()
    }));
    assert_eq!(wide, render(&s));
}

#[test]
fn local_exposure_recovers_distinct_overwhite_values() {
    let cpu = CpuRenderer::default();
    let raw = source();
    let mut s = settings();
    let mut head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    head.cam[0] = [0.45; 3];
    head.cam[1] = [0.8; 3];
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap().rgba;
    let original = render(&s);
    s.exposure = 3.;
    let bright = render(&s);
    assert!(bright[0] >= 254 && bright[4] >= 254);
    s.masks.push(full(LocalAdjustments {
        exposure: -3.,
        ..Default::default()
    }));
    assert_eq!(original, render(&s));
    s.masks[0].opacity = 0.;
    assert_eq!(bright, render(&s));
}

#[test]
fn linear_chroma_uses_working_primaries_and_preserves_y() {
    let input = [-0.037, 0.24, 0.4];
    let wide = color::invert3(&LinearProPhoto.to_linear_srgb_matrix()).unwrap();
    let rgb = color::mat3_apply(&wide, input);
    assert!(rgb.iter().all(|v| *v > 0.));
    let c = |sat, vib| {
        ColorAdjust::from_sliders(
            sat,
            vib,
            1.,
            [1.; 4],
            ProcessVersion::V2,
            false,
            None,
            &Calibration::default(),
        )
        .unwrap()
    };
    let y = luminance(rgb);
    let span = |v: Rgb| v[2] - v[0];
    for (sat, vib) in [
        (0., 100.),
        (100., 0.),
        (0., -65.),
        (-30., 0.),
        (-100., -100.),
    ] {
        let op = c(sat, vib);
        let out = chroma(rgb, &op);
        assert!((luminance(out) - y).abs() < 2e-6);
        if sat < 0. || vib < 0. {
            assert!(span(out) < span(rgb));
        } else {
            assert!(span(out) > span(rgb));
        }
        if sat == -100. {
            assert_eq!(out, [y; 3]);
        }
        if vib == 100. {
            // sRGB has already reached a face. The working-space chroma
            // still responds to Vibrance and can leave the output gamut.
            assert!(LinearProPhoto.to_linear_srgb(out)[0] < input[0] - 0.01);
        }
    }
}

#[test]
fn tone_extends_past_white_and_does_not_floor_signed_channels() {
    let lut = std::array::from_fn(|i| 0.1 + 0.7 * i as f32 / (TONE_LUT_SIZE - 1) as f32);
    let dark = tone([-0.2, -0.1, 0.1], &lut);
    assert!(dark[0] < 0. && dark[2] > 0.);
    let first = tone([1.2; 3], &lut);
    let second = tone([2.2; 3], &lut);
    assert!((second[0] - first[0] - 1.).abs() < 1e-6 && second[0] > 1.);
    let mut last = -1.;
    for step in 0..=512 {
        let gray = tone([step as f32 / 128.; 3], &lut);
        assert_eq!(gray, [gray[0]; 3]);
        assert!(gray[0] > last);
        last = gray[0];
    }
}

#[test]
fn full_mask_matches_global_tone_color_dehaze_and_grade() {
    let raw = source();
    let cpu = CpuRenderer::default();
    for adaptive in [false, true] {
        let mut local = settings();
        local.set_adaptive_tone(adaptive);
        local.spatial_dehaze = adaptive;
        let mut global = local.clone();
        let mut a = LocalAdjustments {
            exposure: 0.65,
            contrast: 25.,
            highlights: -75.,
            shadows: 59.,
            whites: -40.,
            blacks: 18.,
            saturation: -35.,
            vibrance: 43.,
            dehaze: 47.,
            ..Default::default()
        };
        a.color_grade.global.sat = 20.;
        a.color_grade.global.hue = 300.;
        global.exposure = a.exposure;
        global.contrast = a.contrast;
        // Since V2.2 these are 1.2 times as strong in a mask.
        let tone = if adaptive { 1.2 } else { 1. };
        global.highlights = a.highlights * tone;
        global.shadows = a.shadows * tone;
        global.whites = a.whites;
        global.blacks = a.blacks;
        global.saturation = a.saturation;
        global.vibrance = a.vibrance;
        global.dehaze = a.dehaze * tone;
        global.color_grade = a.color_grade;
        local.masks.push(full(a));
        let reference = image(&cpu, &raw, &global);
        let masked = image(&cpu, &raw, &local);
        let differing = reference
            .rgba
            .iter()
            .zip(&masked.rgba)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(differing, 0, "adaptive {adaptive}");
    }
}

#[test]
fn range_refinement_uses_the_same_display_as_the_masked_render() {
    let raw = source();
    let cpu = CpuRenderer::default();
    let mut s = settings();
    s.vibrance = 50.;
    s.spatial_dehaze = true;
    s.dehaze = 30.;
    s.color_grade.global.hue = 60.;
    s.color_grade.global.sat = 17.;
    let reference = image(&cpu, &raw, &s);
    let mut m = full(LocalAdjustments {
        exposure: -2.,
        ..Default::default()
    });
    m.components[0].range = Some(RangeMask {
        channel: RangeChannel::Red,
        low: 0.48,
        high: 1.,
        feather: 0.,
    });
    s.masks.push(m);
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    let coverage = cpu
        .render_mask_coverage(&head, &raw, &s, &s.masks[0], None)
        .unwrap();
    let edited = cpu.render_working(&head, &raw, &s, None).unwrap();
    let mut counts = [0; 2];
    for ((original, after), c) in reference
        .rgba
        .chunks_exact(4)
        .zip(edited.rgba.chunks_exact(4))
        .zip(coverage.coverage)
    {
        if original[0] < 121 {
            assert_eq!(c, 0.);
            assert_eq!(original, after);
            counts[0] += 1;
        } else if original[0] > 124 {
            assert_eq!(c, 1.);
            assert!(after[0] < original[0]);
            counts[1] += 1;
        }
    }
    assert!(counts.into_iter().all(|n| n > 0));
}

#[test]
fn native_window_preview_and_output_transform_share_the_wide_tail() {
    let cpu = CpuRenderer::default();
    let raw = source();
    let mut s = settings();
    s.edge_demosaic = true;
    s.set_adaptive_tone(true);
    s.spatial_dehaze = true;
    s.exposure = 0.4;
    s.vibrance = 75.;
    s.saturation = 12.;
    s.highlights = -45.;
    s.sharpen.amount = 55.;
    s.sharpen.masking = 40.;
    s.color_nr = 25.;
    s.luma_nr = 30.;
    let mut mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.1, 0.2],
        end: [0.8, 0.6],
    });
    mask.adjustments = LocalAdjustments {
        noise: 55.,
        sharpness: 35.,
        exposure: 0.3,
        dehaze: -25.,
        hue: 37.,
        temp: 18.,
        tint: -10.,
        shadows: 35.,
        saturation: -60.,
        ..Default::default()
    };
    mask.adjustments.color_grade.global.sat = 12.;
    s.masks.push(mask);
    let transform = |src: &[f32], dst: &mut [f32]| -> Result<()> {
        for (source, target) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
            assert!(source.iter().all(|v| (0.0..=1.).contains(v)));
            target.copy_from_slice(&[source[2], source[0], source[1]]);
        }
        Ok(())
    };
    for precision in [false, true] {
        s.float_sharpen = precision;
        let params = RenderParams::full();
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        let sharpening = cpu.render_sharpen_mask(&head, &raw, &s, None).unwrap();
        assert_eq!(
            (sharpening.width, sharpening.height),
            (raw.width, raw.height)
        );
        assert!(sharpening
            .rgba
            .chunks_exact(4)
            .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
        for p in [
            params,
            RenderParams {
                downsample: 4,
                region: None,
            },
        ] {
            let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
            let cached = cpu
                .render_working_with_output(&head, &raw, &s, Some(&transform), None)
                .unwrap()
                .unwrap();
            let exported = cpu
                .render_with_output(&raw, &s, &p, None, Some(&transform))
                .unwrap()
                .image;
            assert!(cached.rgba == exported.rgba);
            assert_ne!(
                cached.rgba,
                cpu.render_working(&head, &raw, &s, None).unwrap().rgba
            );
            if p.downsample != 1 {
                continue;
            }
            let window = (63, 41, 34, 29);
            let wp = viewport::params(&raw, &s, window).unwrap();
            let head = cpu.working_image_for_settings(&raw, &wp, &s, None).unwrap();
            let zoom = viewport::render_checked_with_output(
                &cpu,
                &head,
                &raw,
                &s,
                window,
                Some(&transform),
                None,
            )
            .unwrap()
            .unwrap();
            for (row, pixels) in zoom.rgba.chunks_exact(zoom.width * 4).enumerate() {
                let offset = ((row + window.1) * raw.width + window.0) * 4;
                assert_eq!(pixels, &exported.rgba[offset..offset + pixels.len()]);
            }
        }
    }
}

#[test]
fn overlapping_noise_replaces_only_noise_and_keeps_color_adjustments() {
    check_noise_stack(settings());
}

#[test]
fn overlapping_noise_keeps_color_edits_in_srgb() {
    let mut s = settings();
    assert!(s.set_working_space(LinearSrgb));
    check_noise_stack(s.clone());
    s.set_profile(Profile::Camera);
    check_noise_stack(s);
}

#[test]
fn older_noise_masks_keep_their_display_order_until_an_explicit_edit() {
    let raw = source();
    let cpu = CpuRenderer::default();
    let mut s = settings();
    s.set_profile(Profile::Camera);
    s.noise_before_local = false;
    let mask = full(LocalAdjustments {
        noise: 60.,
        ..Default::default()
    });
    s.masks = vec![mask];
    let noise_only = image(&cpu, &raw, &s);
    s.masks.insert(
        0,
        full(LocalAdjustments {
            saturation: -100.,
            ..Default::default()
        }),
    );
    let mut saved = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
    assert!(image(&cpu, &raw, &saved).rgba == noise_only.rgba);
    crate::develop::use_current_noise_filters(&mut saved);
    let controls = image(&cpu, &raw, &saved);
    assert!(controls.rgba != noise_only.rgba);
    assert!(controls
        .rgba
        .chunks_exact(4)
        .all(|p| p[0] == p[1] && p[1] == p[2]));
    let window = (23, 17, 85, 69);
    let params = viewport::params(&raw, &saved, window).unwrap();
    let head = cpu
        .working_image_for_settings(&raw, &params, &saved, None)
        .unwrap();
    let tile = viewport::render_checked(&cpu, &head, &raw, &saved, window, None)
        .unwrap()
        .unwrap();
    for (j, row) in tile.rgba.chunks_exact(window.2 * 4).enumerate() {
        let start = 4 * ((window.1 + j) * controls.width + window.0);
        assert_eq!(row, &controls.rgba[start..start + window.2 * 4]);
    }
    let fit = RenderParams::for_max_dim(&raw, 64);
    let proxy = cpu.render(&raw, &saved, &fit).unwrap().image;
    assert!(proxy
        .rgba
        .chunks_exact(4)
        .all(|p| p[0] == p[1] && p[1] == p[2]));
}

fn check_noise_stack(mut local: DevelopSettings) {
    let raw = source();
    let cpu = CpuRenderer::default();
    let color = full(LocalAdjustments {
        saturation: -100.,
        ..Default::default()
    });
    let noise = full(LocalAdjustments {
        noise: 60.,
        ..Default::default()
    });
    let mut global = local.clone();
    global.color_nr = 60.;
    global.luma_nr = 60.;
    global.masks = vec![color.clone()];
    let expected = image(&cpu, &raw, &global);
    local.masks = vec![color, noise.clone()];
    assert!(image(&cpu, &raw, &local).rgba == expected.rgba);
    local.masks.reverse();
    assert!(image(&cpu, &raw, &local).rgba == expected.rgba);
    local.masks[0].adjustments.noise = 20.;
    local.masks.push(noise);
    assert!(image(&cpu, &raw, &local).rgba == expected.rgba);
    local.masks[2].opacity = 0.5;
    let mixed = image(&cpu, &raw, &local);
    assert!(mixed.rgba != expected.rgba);
    assert!(mixed
        .rgba
        .chunks_exact(4)
        .all(|v| v[0] == v[1] && v[1] == v[2]));
}

#[test]
fn masked_noise_and_recovery_share_the_global_wide_conversion() {
    let raw = source();
    let cpu = CpuRenderer::default();
    let mut local = settings();
    local.set_adaptive_tone(true);
    local.exposure = 0.5;
    let mut global = local.clone();
    global.luma_nr = 45.;
    global.color_nr = 45.;
    let mut mask = full(LocalAdjustments {
        noise: 45.,
        ..Default::default()
    });
    for (h, s) in [(0., 0.), (-65., 55.)] {
        global.highlights = h * 1.2;
        global.shadows = s * 1.2;
        mask.adjustments.highlights = h;
        mask.adjustments.shadows = s;
        local.masks = vec![mask.clone()];
        let global_image = image(&cpu, &raw, &global);
        let local_image = image(&cpu, &raw, &local);
        assert!(global_image.rgba == local_image.rgba);
    }
}

#[test]
fn linear_exposure_has_no_white_face_jump_on_signed_ramps() {
    let to_wide = color::invert3(&LinearProPhoto.to_linear_srgb_matrix()).unwrap();
    for ray in [
        [1., 0., 0.],
        [1., 0.85, -0.02],
        [0.66, 1., -0.46],
        [1., 0.63, -1.64],
        [-0.1, 0.6, 1.],
        [1., 1., 1.],
    ] {
        let mut last = None;
        for i in -448..=384 {
            let input = ray.map(|v| v * (i as f32 / 64.).exp2());
            let rgb = color::mat3_apply(&to_wide, input);
            let encoded = sdr(rgb);
            let y =
                color::mat3_apply(&color::SRGB_TO_XYZ_D65, encoded.map(color::srgb_linearize))[1];
            if let Some((prev, old)) = last {
                assert!(y + 1e-5 >= prev);
                for (v, w) in encoded.into_iter().zip(old) {
                    assert!(
                        f32::abs(v - w) * 255. < 9.,
                        "{input:?} {encoded:?} vs {old:?}"
                    );
                }
            }
            last = Some((y, encoded));
        }
    }
}

#[test]
fn a_full_mask_looks_like_the_whole_photo_in_a_new_v2_edit() {
    let raw = source();
    let cpu = CpuRenderer::default();
    let mut local = DevelopSettings::default();
    local.upgrade_process();
    let mut global = local.clone();
    let a = LocalAdjustments {
        highlights: -75.,
        shadows: 59.,
        vibrance: 43.,
        dehaze: 47.,
        ..Default::default()
    };
    global.highlights = a.highlights * 1.2;
    global.shadows = a.shadows * 1.2;
    global.vibrance = a.vibrance;
    global.dehaze = a.dehaze * 1.2;
    local.masks.push(full(a));
    let peak = |local: &DevelopSettings| {
        let (whole, masked) = (image(&cpu, &raw, &global), image(&cpu, &raw, local));
        let pairs = whole.rgba.iter().zip(&masked.rgba);
        pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap()
    };
    assert!(peak(&local) <= 6, "{}", peak(&local));
    // The mask follows the photo, whatever its own saved choice is.
    let same = image(&cpu, &raw, &local);
    local.masks[0].adjustments.smooth_vibrance = true;
    assert_eq!(same, image(&cpu, &raw, &local));
}
