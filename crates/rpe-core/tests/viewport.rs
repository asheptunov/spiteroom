//! Native zoom is a window onto the exported image, including all sensor
//! padding, orientation, display edits and local mask coordinates.
use rpe_core::{
    color,
    render::viewport::{self, Window},
    BrushStroke, CoreError, CpuRenderer, Crop, DecodedRaw, DevelopSettings, LocalAdjustments, Mask,
    MaskGeometry, Orientation, ProcessVersion, RangeMask, RenderParams, RenderedImage, Renderer,
    Sharpen,
};
use std::sync::atomic::AtomicBool;

fn mosaic() -> DecodedRaw {
    let (w, h) = (192usize, 128usize);
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Viewport","orientation":"Normal","width":w,"height":h,
        "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "crop_area":[4,6,183,119],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width: w,
        height: h,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        samples: (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x > 90 && x < 110 && i % 2 == 1 {
                    65535
                } else {
                    ((x * 73 + y * 123 + x * y * 47) % 29417) as u16
                }
            })
            .collect(),
    }
}
fn settings() -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        color_nr: 0.,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn compare(raw: &DecodedRaw, s: &DevelopSettings, rectangles: &[Window]) {
    let renderer = CpuRenderer::default();
    let full = renderer
        .render(raw, s, &RenderParams::full())
        .unwrap()
        .image;
    assert_eq!(viewport::full_size(raw, s), (full.width, full.height));
    for &window in rectangles {
        let params = viewport::params(raw, s, window).unwrap();
        let head = renderer.working_image(raw, &params, None).unwrap();
        let small = viewport::render_checked(&renderer, &head, raw, s, window, None)
            .unwrap()
            .unwrap();
        compare_rows(&full, &small, window);
    }
}
fn compare_rows(full: &RenderedImage, small: &RenderedImage, (x, y, w, h): Window) {
    assert_eq!((w, h), (small.width, small.height));
    for j in 0..h {
        let start = ((y + j) * full.width + x) * 4;
        assert_eq!(
            &small.rgba[j * w * 4..(j + 1) * w * 4],
            &full.rgba[start..start + w * 4],
            "row {j} of ({x},{y},{w},{h})"
        );
    }
}

#[test]
fn all_orientations_straighten_and_edge_windows_preserve_exact_geometry() {
    let mut raw = mosaic();
    let mut s = settings();
    assert_eq!(viewport::full_size(&raw, &s), (183, 119));
    for exif in 1..=8 {
        raw.metadata.orientation = Orientation::from_exif(exif);
        for crop in [
            None,
            Some(Crop {
                x: 0.047,
                y: 0.052,
                width: 0.895,
                height: 0.883,
                angle: -23.1,
            }),
        ] {
            s.crop = crop;
            s.orientation = Some(Orientation::Rotate90);
            let (w, h) = viewport::full_size(&raw, &s);
            compare(
                &raw,
                &s,
                &[
                    (0, 0, 17, 13),
                    (35, 61, 24, 19),
                    (w - 12, h - 9, 12, 9),
                    (w - 1, 0, 1, 1),
                ],
            );
        }
    }
}

#[test]
fn adaptive_tone_manual_nr_and_stacked_masked_sharpening_match_export() {
    let raw = mosaic();
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.15, 0.2],
        max: [0.85, 0.92],
        feather: 0.08,
    });
    mask.components[0].range = Some(RangeMask {
        low: 0.05,
        high: 0.8,
        feather: 0.13,
        ..Default::default()
    });
    mask.adjustments = LocalAdjustments {
        noise: 63.,
        sharpness: 97.,
        exposure: 0.5,
        shadows: 50.,
        ..Default::default()
    };
    let mut second = mask.clone();
    second.adjustments.noise = 0.;
    second.adjustments.highlights = -62.;
    second.components[0].range = None;
    for precision in [false, true] {
        let mut s = DevelopSettings {
            highlights: -80.,
            shadows: 45.,
            adaptive_tone: true,
            color_nr: 61.,
            luma_nr: 55.,
            luma_detail: 68.,
            luma_contrast: 35.,
            float_sharpen: precision,
            sharpen: Sharpen {
                amount: 110.,
                radius: 2.3,
                detail: 50.,
                masking: 30.,
            },
            masks: vec![mask.clone(), second.clone()],
            ..settings()
        };
        compare(
            &raw,
            &s,
            &[(77, 45, 19, 16), (96, 45, 26, 16), (0, 0, 27, 17)],
        );
        s.crop = Some(Crop {
            x: 0.08,
            y: 0.11,
            width: 0.7,
            height: 0.8,
            angle: 4.2,
        });
        s.orientation = Some(Orientation::MirrorHorizontalRotate90);
        compare(&raw, &s, &[(36, 47, 18, 23)]);
    }
}

#[test]
fn cached_window_is_reusable_for_edits_and_rejects_stale_heads() {
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    let mut s = settings();
    let window = (33, 23, 31, 22);
    let params = viewport::params(&raw, &s, window).unwrap();
    assert_eq!(params, RenderParams::for_region(33, 23, 31, 22));
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let stopped = AtomicBool::new(true);
    assert!(
        viewport::render_checked(&cpu, &head, &raw, &s, window, Some(&stopped))
            .unwrap()
            .is_none()
    );
    for value in [1., -1.] {
        s.exposure = value;
        assert_eq!(viewport::params(&raw, &s, window), Some(params));
        let image = viewport::render_checked(&cpu, &head, &raw, &s, window, None)
            .unwrap()
            .unwrap();
        let full = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
        compare_rows(&full, &image, window);
    }
    s.luma_nr = 50.;
    assert_ne!(viewport::params(&raw, &s, window), Some(params));
    assert!(viewport::render_checked(&cpu, &head, &raw, &s, window, None).is_err());
    s.luma_nr = 0.;
    s.profile = rpe_core::Profile::Dcp(rpe_core::dcp::ProfileId::from_sha256([2; 32]));
    assert!(matches!(
        viewport::render_checked(&cpu, &head, &raw, &s, window, None),
        Err(CoreError::Profile(_))
    ));
}

#[test]
fn falls_back_for_invalid_windows_and_ai() {
    let raw = mosaic();
    let mut s = settings();
    for bad in [
        (0, 0, 0, 1),
        (0, 1, 1, 0),
        (184, 0, 1, 1),
        (0, 0, 181, 120),
        (5, 0, usize::MAX, 1),
    ] {
        assert!(viewport::params(&raw, &s, bad).is_none());
    }
    let w = (51, 43, 34, 24);
    s.crop = Some(Crop {
        angle: f32::NAN,
        ..Default::default()
    });
    assert!(!viewport::supports(&s));
    s.crop = None;
    s.ai_denoise.enabled = true;
    assert!(viewport::params(&raw, &s, w).is_none());
    s.ai_denoise.enabled = false;
    s.masks.push(Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![BrushStroke {
            points: vec![],
            size: 0.1,
            feather: 0.5,
            flow: 1.,
            density: 1.,
            erase: false,
            auto_mask: true,
        }],
    }));
    assert!(viewport::params(&raw, &s, w).is_some());
}

#[test]
fn native_xtrans_noise_matches_full_render_after_multiple_zoom_changes() {
    let mut raw = mosaic();
    raw.metadata.cfa_pattern = "GGRGGBGGBGGRRBGRBGGGBGGRGGRGGBBRGBRG".into();
    let mut s = DevelopSettings {
        luma_nr: 77.,
        color_nr: 60.,
        highlights: -70.,
        adaptive_tone: true,
        sharpen: Sharpen {
            amount: 57.,
            ..Default::default()
        },
        ..settings()
    };
    let windows = [(41, 32, 19, 18), (100, 51, 19, 18), (41, 32, 19, 18)];
    compare(&raw, &s, &windows);
    s.process_version = ProcessVersion::V1;
    compare(&raw, &s, &windows);
}

#[test]
fn screen_conversion_precedes_geometry_and_reports_transform_errors() {
    let raw = mosaic();
    let mut s = settings();
    s.crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        angle: 13.,
    });
    let cpu = CpuRenderer::default();
    let window = (23, 35, 33, 31);
    let head = cpu
        .working_image(&raw, &viewport::params(&raw, &s, window).unwrap(), None)
        .unwrap();
    let full = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let convert = |src: &[f32], dst: &mut [f32]| {
        for (value, target) in src.iter().zip(dst) {
            *target = (*value * *value).clamp(0., 1.);
        }
        Ok(())
    };
    let expected = cpu
        .render_working_with_output(&full, &raw, &s, Some(&convert), None)
        .unwrap()
        .unwrap();
    let managed =
        viewport::render_checked_with_output(&cpu, &head, &raw, &s, window, Some(&convert), None)
            .unwrap()
            .unwrap();
    compare_rows(&expected, &managed, window);
    let failed = viewport::render_checked_with_output(
        &cpu,
        &head,
        &raw,
        &s,
        window,
        Some(&|_, _| Err(CoreError::OutputColor("screen".into()))),
        None,
    );
    assert!(matches!(failed, Err(CoreError::OutputColor(_))));
}

#[test]
fn dehaze_drags_and_saved_edits_match_fresh_fit_and_export() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", rpe_core::test_support::XTRANS] {
        let mut raw = mosaic();
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.black_levels = vec![0.; pattern.len()];
        let mut edit = settings();
        rpe_core::develop::set_spatial_dehaze(&mut edit, true);
        let mut mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.25, 0.5],
            end: [0.75, 0.5],
        });
        mask.opacity = 0.75;
        edit.masks.push(mask);
        let window = (55, 19, 74, 64);
        let params = viewport::params(&raw, &edit, window).unwrap();
        let native = cpu.working_image(&raw, &params, None).unwrap();
        let fit = RenderParams::for_max_dim(&raw, 60);
        let preview = cpu.working_image(&raw, &fit, None).unwrap();
        for (global, local, scene_haze, scene_dehaze) in [
            (-100., 0., true, true),
            (0., 0., true, true),
            (0., 100., true, true),
            (50., -100., true, true),
            (50., -100., true, false),
            (50., -100., false, false),
            (100., 0., true, true),
        ] {
            edit.dehaze = global;
            edit.masks[0].adjustments.dehaze = local;
            edit.scene_haze = scene_haze;
            edit.scene_dehaze = scene_dehaze;
            let saved = DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap();
            let patch = viewport::render_checked(&cpu, &native, &raw, &saved, window, None)
                .unwrap()
                .unwrap();
            let full = cpu
                .render(&raw, &edit, &RenderParams::full())
                .unwrap()
                .image;
            compare_rows(&full, &patch, window);
            let cached = cpu.render_working(&preview, &raw, &saved, None).unwrap();
            assert!(
                cached == cpu.render(&raw, &edit, &fit).unwrap().image,
                "{pattern} global {global} local {local}"
            );
        }
        // The interactive preview and a comparison can share one camera
        // head while they develop the scene with different input transforms.
        let mut warm = edit.clone();
        warm.white_balance = rpe_core::WhiteBalance::Custom {
            temperature: 7200.,
            tint: 12.,
        };
        warm.contrast = 30.;
        let mut wide = edit.clone();
        wide.set_profile(rpe_core::Profile::Linear);
        assert!(wide.set_working_space(color::WorkingSpace::LinearProPhoto));
        wide.exposure = -1.;
        wide.color_grade.shadows.luma = 20.;
        let check = |s: &DevelopSettings| {
            let cached = cpu.render_working(&preview, &raw, s, None).unwrap();
            assert!(cached == cpu.render(&raw, s, &fit).unwrap().image);
        };
        rayon::join(|| check(&warm), || check(&wide));
        check(&edit);
    }
}

#[test]
fn signed_reconstruction_with_haze_and_local_edits_matches_native_export() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", rpe_core::test_support::XTRANS] {
        let mut raw = mosaic();
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.black_levels = vec![2048.; pattern.len()];
        let mut mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.12, 0.19],
            end: [0.92, 0.78],
        });
        mask.adjustments = LocalAdjustments {
            dehaze: -68.,
            noise: 40.,
            shadows: 40.,
            sharpness: 30.,
            ..Default::default()
        };
        let mut second = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.16, 0.11],
            max: [0.77, 0.76],
            feather: 0.45,
        });
        second.opacity = 0.79;
        second.adjustments.highlights = 98.;
        second.adjustments.shadows = -81.;
        let mut s = DevelopSettings {
            spatial_dehaze: true,
            dehaze: 57.,
            highlights: -75.,
            shadows: 85.,
            luma_nr: 55.,
            color_nr: 43.,
            float_sharpen: true,
            sharpen: Sharpen {
                amount: 55.,
                ..Default::default()
            },
            masks: vec![mask, second],
            ..Default::default()
        };
        assert!(s.upgrade_process());
        assert!(s.noise_before_local && s.signed_luminance && s.signed_color_guide);
        s.set_adaptive_tone(true);
        let window = (76, 49, 24, 14);
        let params = viewport::params(&raw, &s, window).unwrap();
        let (left, top, _, _) = params.region.unwrap();
        assert!(left > 0 || top > 0);
        let mut previous = cpu.working_image(&raw, &params, None).unwrap();
        for edge in [true, false] {
            s.edge_demosaic = edge;
            assert!(!previous.matches_demosaic(&raw, &s));
            let head = cpu
                .working_image_for_settings(&raw, &params, &s, None)
                .unwrap();
            assert!(head.matches_demosaic(&raw, &s));
            let expected = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
            for source in [&previous, &head] {
                let patch = viewport::render_checked(&cpu, source, &raw, &s, window, None)
                    .unwrap()
                    .unwrap();
                compare_rows(&expected, &patch, window);
            }
            previous = head;
        }
        s.edge_demosaic = true;
        s.orientation = Some(Orientation::MirrorHorizontalRotate90);
        s.crop = Some(Crop {
            x: 0.08,
            y: 0.12,
            width: 0.80,
            height: 0.73,
            angle: -6.5,
        });
        compare(&raw, &s, &[(32, 47, 19, 23), (0, 0, 12, 11)]);
    }
}

#[test]
fn native_color_prefix_tracks_padded_windows_and_overlapping_noise_masks() {
    let cpu = CpuRenderer::default();
    for pattern in ["GRBG", rpe_core::test_support::XTRANS] {
        let mut raw = mosaic();
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.black_levels = vec![2048.; pattern.len()];
        let raw = std::sync::Arc::new(raw);
        let mut cache = viewport::NativeHeadCache::default();
        let mut s = DevelopSettings::default();
        assert!(s.upgrade_process());
        for (amount, opacity) in [(65., 0.75), (29., 0.6)] {
            let mut mask = Mask::from_geometry(MaskGeometry::Linear {
                start: [0.06, 0.87],
                end: [0.83, 0.14],
            });
            mask.adjustments.noise = amount;
            mask.opacity = opacity;
            s.masks.push(mask);
        }
        for (edge, color, smooth) in [(false, 29., 98.), (true, 63.5, 15.)] {
            s.set_edge_demosaic(edge);
            s.color_nr = color;
            s.color_smoothness = smooth;
            let full = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
            for window in [
                (7, 0, 39, 19),
                (36, 52, 41, 17),
                (160, 103, 23, 16),
                (7, 0, 39, 19),
            ] {
                let params = viewport::params(&raw, &s, window).unwrap();
                let head = cache.prepare(&cpu, &raw, &params, &s, None).unwrap();
                let patch = viewport::render_checked(&cpu, head, &raw, &s, window, None)
                    .unwrap()
                    .unwrap();
                compare_rows(&full, &patch, window);
            }
        }
    }
}

#[test]
fn zero_ai_amount_replays_manual_noise_at_fit_native_and_export() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", rpe_core::test_support::XTRANS] {
        let mut raw = mosaic();
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.black_levels = vec![0.; pattern.len()];
        let raw = std::sync::Arc::new(raw);
        for upgrade in [false, true] {
            let mut manual = DevelopSettings::default();
            if upgrade {
                assert!(manual.upgrade_process());
                manual.set_edge_demosaic(true);
                let mut mask = Mask::from_geometry(MaskGeometry::Linear {
                    start: [0.1, 0.2],
                    end: [0.9, 0.8],
                });
                mask.adjustments.noise = 75.;
                mask.adjustments.blend_noise = true;
                manual.masks.push(mask);
            }
            manual.color_nr = 60.;
            manual.luma_nr = 35.;
            let mut zero = manual.clone();
            zero.ai_denoise.enabled = true;
            zero.ai_denoise.amount = 0.;
            let zero = DevelopSettings::from_json(&zero.to_json().unwrap()).unwrap();
            assert!(zero.ai_denoise.enabled);
            assert!(!zero.ai_denoise.requested());
            assert_eq!(zero.uses_edge_demosaic(), upgrade);
            let mut active = zero.clone();
            active.ai_denoise.amount = 50.;
            assert!(!viewport::supports(&active));
            let window = (36, 52, 41, 17);
            for ds in [4, 2, 1] {
                let p = RenderParams {
                    downsample: ds,
                    region: None,
                };
                let expected = cpu.render(&raw, &manual, &p).unwrap().image;
                assert_eq!(cpu.render(&raw, &zero, &p).unwrap().image, expected);
                let mut head = cpu
                    .working_image_for_settings(&raw, &p, &zero, None)
                    .unwrap();
                if ds == 1 {
                    let plate = rpe_core::AiPlate::new(
                        head.width,
                        head.height,
                        vec![[65535, 0, 0]; head.width * head.height],
                    )
                    .unwrap();
                    assert!(cpu.set_ai_plate(&mut head, Some(plate)));
                    assert_ne!(
                        cpu.render_working(&head, &raw, &active, None).unwrap(),
                        expected
                    );
                    let params = viewport::params(&raw, &zero, window).unwrap();
                    assert_eq!(Some(params), viewport::params(&raw, &manual, window));
                    let mut cache = viewport::NativeHeadCache::default();
                    let region = cache.prepare(&cpu, &raw, &params, &zero, None).unwrap();
                    let patch = viewport::render_checked(&cpu, region, &raw, &zero, window, None)
                        .unwrap()
                        .unwrap();
                    compare_rows(&expected, &patch, window);
                }
                assert_eq!(
                    cpu.render_working(&head, &raw, &zero, None).unwrap(),
                    expected
                );
            }
        }
    }
}

#[path = "viewport/mask.rs"]
mod mask;

#[path = "viewport/reduced.rs"]
mod reduced;

#[path = "viewport/auto_mask.rs"]
mod auto_mask;
