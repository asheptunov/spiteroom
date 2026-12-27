use super::super::{tests::synth_raw, *};
use crate::test_support::plain_v2;
use std::sync::atomic::AtomicUsize;

fn mosaic() -> DecodedRaw {
    synth_raw(64, 48, 4095, [1.; 4], None, |x, y| {
        (430 + ((x * 29 + y * 11) % 700)) as u16
    })
}

fn identity(src: &[f32], dst: &mut [f32]) -> Result<()> {
    dst.copy_from_slice(src);
    Ok(())
}

fn sharpened_strips() -> (DecodedRaw, DevelopSettings) {
    // Two complete strips and a short final one, with detail across both seams.
    let raw = synth_raw(64, 273, 4095, [1.; 4], None, |x, y| {
        (430 + ((x * 29 + y * 11) % 700)) as u16
    });
    let mut mask = Mask::from_geometry(crate::develop::MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 0.],
    });
    mask.adjustments.sharpness = 90.;
    let mut settings = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: crate::V2Minor::LATEST,
        float_sharpen: true,
        masks: vec![mask],
        color_nr: 0.,
        ..Default::default()
    };
    settings.sharpen.amount = 120.;
    settings.sharpen.masking = 12.;
    settings.sharpen.radius = 2.3;
    (raw, settings)
}

#[test]
fn float_transform_sees_both_sharpening_passes_once_per_final_row() {
    let (raw, settings) = sharpened_strips();
    let cpu = CpuRenderer::default();
    let full = RenderParams::full();
    let base = cpu.render(&raw, &settings, &full).unwrap().image;
    let mut local = settings.clone();
    local.sharpen.amount = 0.;
    let mut global = settings.clone();
    global.masks.clear();
    for alternative in [local, global] {
        assert_ne!(base, cpu.render(&raw, &alternative, &full).unwrap().image);
    }
    let rows = AtomicUsize::new(0);
    let fractional = AtomicBool::new(false);
    let convert = |src: &[f32], dst: &mut [f32]| {
        rows.fetch_add(1, Ordering::Relaxed);
        for (s, d) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
            if (s[1] * 255.).fract() > 0.01 {
                fractional.store(true, Ordering::Relaxed);
            }
            d.copy_from_slice(&[s[1], 0.25, 0.75]);
        }
        Ok(())
    };
    let render = |params| {
        cpu.render_with_output(&raw, &settings, &params, None, Some(&convert))
            .unwrap()
            .image
    };
    let converted = render(full);
    assert_eq!(rows.load(Ordering::Relaxed), base.height);
    assert!(fractional.load(Ordering::Relaxed));
    for (a, b) in base
        .rgba
        .chunks_exact(4)
        .zip(converted.rgba.chunks_exact(4))
    {
        assert_eq!(b, [a[1], 64, 191, 255]);
    }
    assert_eq!(
        crop_rendered(converted, 11, 120, 31, 149),
        render(RenderParams::for_region(11, 120, 31, 149))
    );
}

#[test]
fn float_transform_failure_or_cancellation_in_last_strip_discards_the_frame() {
    let (raw, settings) = sharpened_strips();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for fail in [true, false] {
        let rows = AtomicUsize::new(0);
        let cancel = AtomicBool::new(false);
        let convert = |src: &[f32], dst: &mut [f32]| {
            if rows.fetch_add(1, Ordering::Relaxed) == 256 {
                if fail {
                    return Err(CoreError::OutputColor("last strip".into()));
                }
                cancel.store(true, Ordering::Relaxed);
            }
            identity(src, dst)
        };
        let result =
            cpu.render_working_with_output(&head, &raw, &settings, Some(&convert), Some(&cancel));
        assert!(rows.load(Ordering::Relaxed) > 256);
        if fail {
            assert!(
                matches!(result,Err(CoreError::OutputColor(message)) if message == "last strip")
            );
        } else {
            assert!(result.unwrap().is_none());
        }
    }
}

#[test]
fn identity_matches_both_processes_regions_and_ai() {
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    let mut mask = Mask::from_geometry(crate::develop::MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 0.],
    });
    mask.adjustments.exposure = 0.5;
    mask.adjustments.sharpness = 25.;
    let mut s = DevelopSettings {
        masks: vec![mask],
        ..Default::default()
    };
    for version in [ProcessVersion::V1, ProcessVersion::V2] {
        s.process_version = version;
        for params in [
            RenderParams::full(),
            RenderParams::for_region(10, 9, 28, 13),
        ] {
            let normal = cpu.render(&raw, &s, &params).unwrap();
            let converted = cpu
                .render_with_output(&raw, &s, &params, None, Some(&identity))
                .unwrap();
            assert_eq!(normal.image, converted.image);
            assert_eq!(normal.histogram.bins, converted.histogram.bins);
        }
    }
    let full = RenderParams::full();
    let plate = AiPlate::new(64, 48, vec![[4600, 4900, 4200]; 64 * 48]).unwrap();
    s.ai_denoise.enabled = true;
    s.ai_denoise.amount = 100.;
    let reference = cpu
        .render_with_ai_plate(&raw, &s, &full, Some(plate.clone()))
        .unwrap();
    let converted = cpu
        .render_with_output(&raw, &s, &full, Some(plate), Some(&identity))
        .unwrap();
    assert_eq!(reference.image, converted.image);
}

fn channel_curve(src: &[f32], dst: &mut [f32]) -> Result<()> {
    for (p, q) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
        q.copy_from_slice(&[p[1] * p[1], p[0].sqrt(), 0.25 + p[2] * 0.5]);
    }
    Ok(())
}

fn compare_preview_pair(
    raw: &DecodedRaw,
    s: &DevelopSettings,
    params: RenderParams,
    window: Option<viewport::Window>,
) {
    let cpu = CpuRenderer::default();
    let mut head = cpu
        .working_image_for_settings(raw, &params, s, None)
        .unwrap();
    if s.ai_denoise.enabled {
        let (w, h) = (head.width, head.height);
        let plate = AiPlate::new(w, h, vec![[4600, 4900, 4200]; w * h]).unwrap();
        assert!(cpu.set_ai_plate(&mut head, Some(plate)));
    }
    let single = |output: Option<&OutputTransform<'_>>| {
        match window {
            Some(w) => viewport::render_checked_with_output(&cpu, &head, raw, s, w, output, None),
            None => cpu.render_working_with_output(&head, raw, s, output, None),
        }
        .unwrap()
        .unwrap()
    };
    let base = single(None);
    let device = single(Some(&channel_curve));
    assert_ne!(base, device);
    let calls = AtomicUsize::new(0);
    let transform = |src: &[f32], dst: &mut [f32]| {
        calls.fetch_add(1, Ordering::Relaxed);
        channel_curve(src, dst)
    };
    let (original, screen) = render_preview_pair(&cpu, &head, raw, s, window, &transform, None)
        .unwrap()
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), head.height);
    assert_eq!(original, base);
    assert_eq!(screen, device);
    let split = super::separate_previews(|output| Ok(Some(single(output))), &channel_curve, None)
        .unwrap()
        .unwrap();
    assert_eq!(split, (base, device));
}

#[test]
fn preview_pair_bounds_extra_crop_storage_and_rejects_incomplete_heads() {
    use viewport::needs_separate_passes as split;
    let mut s = DevelopSettings::default();
    assert!(!split(6000, 4000, None, &s));
    s.crop = Some(crate::develop::Crop {
        x: 0.12,
        y: 0.2,
        width: 0.25,
        height: 0.25,
        angle: 2.,
    });
    assert!(split(6000, 4000, None, &s));
    assert!(!split(4096, 2048, None, &s));
    assert!(split(4096, 2049, None, &s));
    assert!(split(6000, 4000, Some((0, 0, 512, 384)), &s));
    assert!(!split(6000, 4000, Some((0, 0, 6000, 3900)), &s));
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    for x in [0, 8] {
        let p = RenderParams::for_region(x, 0, 24, 16);
        let head = cpu.working_image(&raw, &p, None).unwrap();
        assert!(render_preview_pair(&cpu, &head, &raw, &s, None, &identity, None).is_err());
    }
}

#[test]
fn large_preview_stops_between_passes_and_propagates_device_errors() {
    let blank = || RenderedImage {
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 255],
    };
    let cancelled = AtomicBool::new(false);
    let interrupt = |transform: Option<&OutputTransform<'_>>| {
        assert!(transform.is_none());
        cancelled.store(true, Ordering::Relaxed);
        Ok(Some(blank()))
    };
    assert!(
        super::separate_previews(interrupt, &identity, Some(&cancelled))
            .unwrap()
            .is_none()
    );
    assert!(super::separate_previews(|_| Ok(None), &identity, None)
        .unwrap()
        .is_none());
    let fail = |transform: Option<&OutputTransform<'_>>| match transform {
        None => Ok(Some(blank())),
        Some(_) => Err(CoreError::OutputColor("device".into())),
    };
    assert!(super::separate_previews(fail, &identity, None).is_err());
}

#[test]
fn preview_pair_matches_both_outputs_across_strips_masks_and_geometry() {
    let (raw, mut s) = sharpened_strips();
    s.masks[0].adjustments.noise = 37.;
    s.luma_nr = 45.;
    s.color_nr = 32.;
    s.orientation = Some(crate::metadata::Orientation::Rotate90);
    s.crop = Some(crate::develop::Crop {
        x: 0.07,
        y: 0.14,
        width: 0.8,
        height: 0.72,
        angle: 3.5,
    });
    for (version, before, float) in [
        (ProcessVersion::V1, false, false),
        (ProcessVersion::V2, false, false),
        (ProcessVersion::V2, true, false),
        (ProcessVersion::V2, true, true),
    ] {
        s.process_version = version;
        s.sharpen_before_output = before;
        s.float_sharpen = float;
        compare_preview_pair(&raw, &s, RenderParams::full(), None);
        compare_preview_pair(&raw, &s, RenderParams::for_max_dim(&raw, 120), None);
        let win = (36, 4, 50, 16);
        let p = viewport::params(&raw, &s, win).unwrap();
        compare_preview_pair(&raw, &s, p, Some(win));
    }
    s.sharpen.amount = 0.;
    s.masks[0].adjustments.sharpness = 0.;
    s.ai_denoise.enabled = true;
    s.ai_denoise.amount = 100.;
    compare_preview_pair(&raw, &s, RenderParams::full(), None);
}

#[test]
fn preview_pair_cancellation_and_bad_output_discard_both_buffers() {
    let (raw, mut s) = sharpened_strips();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let cancel = AtomicBool::new(true);
    let stop = |src: &[f32], dst: &mut [f32]| {
        cancel.store(true, Ordering::Relaxed);
        identity(src, dst)
    };
    let render = |s: &DevelopSettings, window, f: &OutputTransform<'_>| {
        render_preview_pair(&cpu, &head, &raw, s, window, f, Some(&cancel))
    };
    assert!(render(&s, None, &identity).unwrap().is_none());
    cancel.store(false, Ordering::Relaxed);
    assert!(render(&s, Some((0, 0, 0, 1)), &identity).is_err());
    for (before, float) in [(false, false), (true, false), (true, true)] {
        s.sharpen_before_output = before;
        s.float_sharpen = float;
        assert!(matches!(
            render(&s, None, &|_, _| Ok(())),
            Err(CoreError::OutputColor(_))
        ));
        assert!(render(&s, None, &stop).unwrap().is_none());
        cancel.store(false, Ordering::Relaxed);
    }
}

#[test]
fn conversion_receives_unquantized_final_pixels_and_skips_overlays() {
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let mut settings = DevelopSettings::default();
    settings.sharpen.amount = 0.;
    let mut mask = Mask::from_geometry(crate::develop::MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 0.],
    });
    mask.adjustments.exposure = 0.8;
    settings.masks.push(mask);
    let rows = AtomicUsize::new(0);
    let fractional = AtomicBool::new(false);
    let transform = |src: &[f32], dst: &mut [f32]| {
        rows.fetch_add(1, Ordering::Relaxed);
        if src.iter().any(|v| (v * 255.0).fract().abs() > 0.01) {
            fractional.store(true, Ordering::Relaxed);
        }
        for (a, b) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
            b.copy_from_slice(&[0.25, a[1], 0.75]);
        }
        Ok(())
    };
    let base = cpu
        .render_working_checked(&head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    let converted = cpu
        .render_working_with_output(&head, &raw, &settings, Some(&transform), None)
        .unwrap()
        .unwrap();
    assert!(fractional.load(Ordering::Relaxed));
    for (a, b) in base
        .rgba
        .chunks_exact(4)
        .zip(converted.rgba.chunks_exact(4))
    {
        assert_eq!(b, [64, a[1], 191, 255]);
    }
    let overlay = cpu
        .render_sharpen_mask(&head, &raw, &settings, None)
        .unwrap();
    assert!(overlay
        .rgba
        .chunks_exact(4)
        .all(|p| p[0] == p[1] && p[1] == p[2]));
    assert_eq!(rows.load(Ordering::Relaxed), head.height);
    assert_eq!(
        base,
        cpu.render_working(&head, &raw, &settings, None).unwrap()
    );
}

#[test]
fn cancellation_and_transform_errors_discard_partial_rows() {
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let settings = DevelopSettings::default();
    let cancel = AtomicBool::new(false);
    let render = |transform: &OutputTransform<'_>| {
        cpu.render_working_with_output(&head, &raw, &settings, Some(transform), Some(&cancel))
    };
    assert!(
        matches!(render(&|_, _| Err(CoreError::OutputColor("test".into()))), Err(CoreError::OutputColor(message)) if message == "test")
    );
    assert!(matches!(
        render(&|_, _| Ok(())),
        Err(CoreError::OutputColor(_))
    ));
    let stopping = |src: &[f32], dst: &mut [f32]| {
        cancel.store(true, Ordering::Relaxed);
        identity(src, dst)
    };
    assert!(render(&stopping).unwrap().is_none());
    assert!(render(&|_, _| panic!("cancelled row reached transform"))
        .unwrap()
        .is_none());
}

#[test]
fn standard_sharpening_preserves_fraction_and_exact_identity_at_rounding_boundaries() {
    for code in 0..=255 {
        let half = (code as f32 + 0.5) / 255.;
        for input in [
            half.next_down(),
            half,
            half.next_up(),
            (code as f32 + 0.173) / 255.,
        ] {
            let input = input.min(1.);
            let base = (input * 255. + 0.5) as u8;
            for target in 0..=255 {
                let value = super::corrected(input, target);
                assert!((0.0..=1.0).contains(&value));
                assert_eq!((value * 255. + 0.5) as u8, target);
                if base == target {
                    assert_eq!(value, input);
                }
                let expected = (input + (f32::from(target) - f32::from(base)) / 255.).clamp(0., 1.);
                assert!((value - expected).abs() < 4e-7);
            }
        }
    }
}

#[test]
fn managed_standard_strips_develop_each_pixel_once_even_at_seams() {
    let raw = synth_raw(48, 785, 4095, [1.; 4], None, |_, _| 420);
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let mut settings = DevelopSettings::default();
    plain_v2(&mut settings);
    settings.sharpen.radius = 3.;
    settings.sharpen.masking = 32.;
    let pass = SharpenPass::for_render(&settings, &cpu.calibration, &head);
    let count = AtomicUsize::new(0);
    let pixel = |x: usize, y: usize| {
        count.fetch_add(1, Ordering::Relaxed);
        [((x + 5 * y) % 151) as f32 / 255.; 3]
    };
    let mut original = RenderedImage {
        width: head.width,
        height: head.height,
        rgba: vec![0; 4 * head.width * head.height],
    };
    let target = super::Target {
        convert: Some(&identity),
        original: Some(&mut original),
    };
    let image = super::sharpened(&head, &settings, &[], pass, pixel, target, None)
        .unwrap()
        .unwrap();
    assert_eq!(count.load(Ordering::Relaxed), head.width * head.height);
    assert!(original == image);
    let mut expected = image.clone();
    for (i, rgba) in expected.rgba.chunks_exact_mut(4).enumerate() {
        super::quantize(rgba, &pixel(i % head.width, i / head.width));
    }
    SharpenPass::for_render(&settings, &cpu.calibration, &head)
        .unwrap()
        .apply(&mut expected, &settings, None)
        .unwrap();
    assert!(image == expected);
}

fn upgraded_strips() -> (DecodedRaw, DevelopSettings) {
    let (raw, original) = sharpened_strips();
    let mut s = DevelopSettings::default();
    plain_v2(&mut s);
    s.sharpen = original.sharpen;
    s.masks = original.masks;
    let mut vertical = Mask::from_geometry(crate::develop::MaskGeometry::Linear {
        start: [0., 0.8],
        end: [0., 1.],
    });
    vertical.adjustments.sharpness = 65.;
    vertical.opacity = 0.7;
    s.masks.push(vertical);
    (raw, s)
}

#[test]
fn upgraded_standard_output_sharpens_before_conversion_including_local_masks_and_strips() {
    let (raw, s) = upgraded_strips();
    let cpu = CpuRenderer::default();
    for (global, local) in [(true, false), (false, true), (true, true)] {
        let mut s = s.clone();
        if !global {
            s.sharpen.amount = 0.;
        }
        if !local {
            s.masks.clear();
        }
        for downsample in [1, 2, 4] {
            let params = RenderParams {
                downsample,
                region: None,
            };
            let srgb = cpu.render(&raw, &s, &params).unwrap().image;
            let calls = AtomicUsize::new(0);
            let fractional = AtomicBool::new(false);
            let permute = |src: &[f32], dst: &mut [f32]| {
                calls.fetch_add(1, Ordering::Relaxed);
                if src.iter().any(|v| (v * 255.).fract() > 0.05) {
                    fractional.store(true, Ordering::Relaxed);
                }
                for (input, out) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
                    out.copy_from_slice(&[input[1], input[2], input[0]]);
                }
                Ok(())
            };
            let device = cpu
                .render_with_output(&raw, &s, &params, None, Some(&permute))
                .unwrap()
                .image;
            assert_eq!(calls.load(Ordering::Relaxed), srgb.height);
            assert!(fractional.load(Ordering::Relaxed));
            assert!(device
                .rgba
                .chunks_exact(4)
                .zip(srgb.rgba.chunks_exact(4))
                .all(|(a, b)| a == [b[1], b[2], b[0], 255]));
            if downsample == 1 {
                let region = RenderParams::for_region(13, 103, 38, 166);
                let tile = cpu
                    .render_with_output(&raw, &s, &region, None, Some(&permute))
                    .unwrap()
                    .image;
                assert_eq!(tile, crop_rendered(device, 13, 103, 38, 166));
            }
        }
    }
}

#[test]
fn old_v2_keeps_device_sharpening_and_unmanaged_output_is_unchanged() {
    let (raw, mut s) = upgraded_strips();
    // Isolate the output-order revision before low-bit sharpening changed.
    s.smooth_low_bit_edges = false;
    let cpu = CpuRenderer::default();
    let mut old = s.clone();
    old.sharpen_before_output = false;
    let saved = old.to_json().unwrap();
    assert!(!saved.contains("sharpen_before_output"));
    let old = DevelopSettings::from_json(&saved).unwrap();
    let full = RenderParams::full();
    let convert = |src: &[f32], dst: &mut [f32]| {
        for (a, b) in src.iter().zip(dst) {
            *b = a * a;
        }
        Ok(())
    };
    let render = |s: &DevelopSettings, out: Option<&OutputTransform<'_>>| {
        cpu.render_with_output(&raw, s, &full, None, out)
            .unwrap()
            .image
    };
    let plain = render(&s, None);
    assert!(plain == render(&old, None));
    assert!(plain == render(&s, Some(&identity)));
    let device = render(&s, Some(&convert));
    assert!(device != render(&old, Some(&convert)));
    for (input, out) in plain.rgba.iter().zip(device.rgba) {
        let expected = (f32::from(*input).powi(2) / 255.).round() as u8;
        assert!(expected.abs_diff(out) <= 1);
    }
    let mut a = s;
    let mut b = old;
    a.float_sharpen = true;
    b.float_sharpen = true;
    assert!(render(&a, Some(&convert)) == render(&b, Some(&convert)));
}

#[test]
fn standard_output_discards_partial_results_on_late_failure_or_cancellation() {
    let (raw, s) = upgraded_strips();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for fail in [true, false] {
        let rows = AtomicUsize::new(0);
        let cancel = AtomicBool::new(false);
        let convert = |src: &[f32], dst: &mut [f32]| {
            if rows.fetch_add(1, Ordering::Relaxed) == 256 {
                if fail {
                    return Err(CoreError::OutputColor("device failed".into()));
                }
                cancel.store(true, Ordering::Relaxed);
            }
            identity(src, dst)
        };
        let result = cpu.render_working_with_output(&head, &raw, &s, Some(&convert), Some(&cancel));
        assert!(rows.load(Ordering::Relaxed) > 256);
        if fail {
            assert!(
                matches!(result, Err(CoreError::OutputColor(message)) if message == "device failed")
            );
        } else {
            assert!(result.unwrap().is_none());
        }
    }
}
