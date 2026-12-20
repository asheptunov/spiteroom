use super::super::{tests::synth_raw, *};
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
