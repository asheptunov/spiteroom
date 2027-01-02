use super::super::tests::synth_raw;
use super::*;
use crate::{Crop, MaskGeometry, Orientation, RangeMask};

fn setup() -> (DecodedRaw, DevelopSettings) {
    let raw = synth_raw(96, 72, 4095, [1.; 4], None, |x, y| {
        (230 + ((x * 29 + y * 11) % 1900)) as u16
    });
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.luma_nr = 54.;
    s.color_nr = 38.;
    s.orientation = Some(Orientation::Rotate90);
    s.crop = Some(Crop {
        x: 0.1,
        y: 0.12,
        width: 0.8,
        height: 0.76,
        angle: 4.,
    });
    let mut mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.14, 0.35],
        end: [0.79, 0.65],
    });
    // One skipped mask and an unrelated active pass before the selection.
    s.masks.push(mask.clone());
    mask.adjustments.exposure = -0.25;
    s.masks.push(mask.clone());
    mask.invert = true;
    mask.opacity = 0.65;
    mask.components[0].range = Some(RangeMask {
        low: 0.35,
        high: 0.77,
        ..Default::default()
    });
    mask.adjustments.noise = 50.;
    mask.adjustments.blend_noise = true;
    mask.adjustments.sharpness = 25.;
    s.masks.push(mask);
    (raw, s)
}

fn change_channels(src: &[f32], dst: &mut [f32]) -> Result<()> {
    for (a, b) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
        b.copy_from_slice(&[a[1], a[2] * 0.5, a[0]]);
    }
    Ok(())
}

fn compare(raw: &DecodedRaw, s: &DevelopSettings, scale: usize) {
    let cpu = CpuRenderer::default();
    let params = RenderParams {
        downsample: scale,
        ..Default::default()
    };
    let mut head = cpu
        .working_image_for_settings(raw, &params, s, None)
        .unwrap();
    if s.ai_denoise.enabled {
        let (w, h) = (head.width, head.height);
        let plate = AiPlate::new(w, h, vec![[4100, 3900, 4300]; w * h]).unwrap();
        assert!(cpu.set_ai_plate(&mut head, Some(plate)));
    }
    let selected = &s.masks[2];
    let expected = cpu
        .render_mask_coverage(&head, raw, s, selected, None)
        .unwrap();
    let photo = cpu
        .render_working_checked(&head, raw, s, None)
        .unwrap()
        .unwrap();
    let screen = cpu
        .render_working_with_output(&head, raw, s, Some(&change_channels), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (photo.width, photo.height),
        (expected.width, expected.height)
    );
    assert_ne!(photo, screen);
    for transform in [None, Some(&change_channels as &OutputTransform<'_>)] {
        let preview = render_mask_preview(&cpu, &head, raw, s, 2, transform, None)
            .unwrap()
            .unwrap();
        let fallback = separate(&cpu, &head, raw, s, selected, transform, None)
            .unwrap()
            .unwrap();
        for p in [preview, fallback] {
            assert_eq!(p.coverage, expected);
            assert_eq!(p.image, photo);
            assert_eq!(p.screen.as_ref(), transform.map(|_| &screen));
        }
    }
}

#[test]
fn selected_range_matches_independent_passes_after_geometry() {
    let (raw, mut s) = setup();
    compare(&raw, &s, 3);
    s.set_adaptive_tone(true);
    s.shadows = 84.;
    s.highlights = -60.;
    s.float_sharpen = true;
    compare(&raw, &s, 1);
    s.ai_denoise.enabled = true;
    s.ai_denoise.amount = 100.;
    compare(&raw, &s, 1);
}

#[test]
fn coverage_survives_without_a_local_adjustment() {
    let (raw, mut s) = setup();
    s.masks[2].adjustments = Default::default();
    compare(&raw, &s, 2);
    s.masks[1].components[0].range = Some(RangeMask::default());
    compare(&raw, &s, 2);
    s.masks[2].opacity = 0.;
    compare(&raw, &s, 2);
}

#[test]
fn a_selected_local_pass_transfers_its_raster_without_a_copy() {
    let (raw, settings) = setup();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let pipeline = DisplayPipeline::new(&raw, &settings, &cpu).unwrap();
    let passes = Prepared::new(&head, &raw, &settings, &pipeline, Some(2), None, None).unwrap();
    assert_eq!(passes.locals.len(), 2);
    let ptr = passes.locals[1].coverage.as_ptr();
    let values = passes.into_coverage().unwrap();
    assert_eq!(values.as_ptr(), ptr);
    assert!(values.iter().any(|x| *x > 0.));
    assert!(values.contains(&0.));
}

#[test]
fn invalid_mask_partial_head_and_failed_device_never_deliver_a_stale_overlay() {
    let (raw, s) = setup();
    let cpu = CpuRenderer::default();
    let mut head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    assert!(render_mask_preview(&cpu, &head, &raw, &s, 3, None, None).is_err());
    let fail = |_: &[f32], _: &mut [f32]| Err(CoreError::OutputColor("test".into()));
    assert!(render_mask_preview(&cpu, &head, &raw, &s, 2, Some(&fail), None).is_err());
    let cancel = AtomicBool::new(false);
    let stop = |src: &[f32], dst: &mut [f32]| {
        cancel.store(true, Ordering::Relaxed);
        change_channels(src, dst)
    };
    for _ in 0..2 {
        assert!(
            render_mask_preview(&cpu, &head, &raw, &s, 2, Some(&stop), Some(&cancel))
                .unwrap()
                .is_none()
        );
    }
    head.origin.0 = 1.;
    assert!(render_mask_preview(&cpu, &head, &raw, &s, 2, None, None).is_err());
}

#[test]
fn gradient_preview_and_overlay_follow_the_saved_version() {
    use crate::{coverage_for_edit, ProcessVersion, V2Minor};
    let raw = synth_raw(80, 48, 4095, [1.; 4], None, |_, _| 700);
    let cpu = CpuRenderer::default();
    let mut mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [20.5 / 80., 0.5],
        end: [60.5 / 80., 0.5],
    });
    mask.opacity = 0.75;
    mask.adjustments.exposure = 1.;
    for (process_version, v2_minor, smooth) in [
        (ProcessVersion::V1, V2Minor::V2_2, false),
        (ProcessVersion::V2, V2Minor::V2_0, false),
        (ProcessVersion::V2, V2Minor::V2_1, false),
        (ProcessVersion::V2, V2Minor::V2_2, true),
    ] {
        let edit = DevelopSettings {
            process_version,
            v2_minor,
            masks: vec![mask.clone()],
            ..Default::default()
        };
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
            .unwrap();
        let preview = render_mask_preview(&cpu, &head, &raw, &edit, 0, None, None)
            .unwrap()
            .unwrap();
        let proxy = coverage_for_edit(&mask, 80, 48, (80, 48), &edit);
        for (x, linear, eased) in [
            (10, 0., 0.),
            (28, 0.2, 0.104),
            (40, 0.5, 0.5),
            (52, 0.8, 0.896),
            (70, 1., 1.),
        ] {
            let expected = if smooth { eased } else { linear };
            assert!((proxy[x] - expected).abs() < 1e-5);
            assert!((preview.coverage.coverage[x] - expected * mask.opacity).abs() < 1e-5);
        }
    }
}
