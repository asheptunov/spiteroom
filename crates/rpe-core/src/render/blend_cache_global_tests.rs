use super::*;
use crate::render::{
    tests::{synth_raw, XTRANS},
    viewport, CpuRenderer, RenderParams,
};
use std::sync::atomic::Ordering;

fn source(xtrans: bool) -> (DecodedRaw, DevelopSettings) {
    let mut raw = synth_raw(180, 144, 4095, [1.8, 1., 1.4, 1.], None, |x, y| {
        ((x * 61 + y * 17 + x * y) % 1100) as u16
    });
    if xtrans {
        raw.metadata.cfa_pattern = XTRANS.into();
        raw.metadata.black_levels = vec![64.; 36];
    }
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    (raw, s)
}

fn retained(head: &WorkingImage) -> Pixels {
    let slot = head.preview_filter.filtered.0.lock().unwrap();
    Arc::clone(&slot.as_ref().unwrap().pixels)
}

#[test]
fn native_exposure_reuses_only_the_current_noise_edit_and_undo_is_exact() {
    for xtrans in [false, true] {
        let (raw, mut s) = source(xtrans);
        s.luma_nr = 40.;
        let initial = s.clone();
        let cpu = CpuRenderer::default();
        let rect = (66, 51, 45, 31);
        let params = viewport::params(&raw, &s, rect).unwrap();
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        let draw = |s: &DevelopSettings| {
            assert_eq!(viewport::params(&raw, s, rect), Some(params));
            viewport::render_checked(&cpu, &head, &raw, s, rect, None)
                .unwrap()
                .unwrap()
        };
        let first = draw(&s);
        let mut last = retained(&head);
        for change in 0..8 {
            match change {
                0 => s.color_nr = 61.,
                1 => s.color_detail = 25.,
                2 => s.color_smoothness = 58.,
                3 => s.luma_nr = 65.,
                4 => s.luma_detail = 73.,
                5 => s.luma_contrast = 21.,
                // On native X-Trans this setting requires a different reconstruction.
                6 if xtrans => {
                    let mut other = s.clone();
                    other.balance_xtrans_guide = !s.balance_xtrans_guide;
                    assert!(!head.matches_demosaic(&raw, &other));
                    continue;
                }
                6 => s.balance_xtrans_guide = !s.balance_xtrans_guide,
                _ => s = initial.clone(),
            }
            let image = draw(&s);
            let next = retained(&head);
            assert!(
                !Arc::ptr_eq(&last, &next),
                "change {change}, X-Trans {xtrans}"
            );
            assert_eq!(Arc::strong_count(&last), 1);
            if change == 7 {
                assert_eq!(image, first);
            }
            s.exposure += 0.1;
            let edited = draw(&s);
            assert!(Arc::ptr_eq(&next, &retained(&head)));
            // Rebuild from independent camera samples and filter state.
            let cold = cpu
                .working_image_for_settings(&raw, &params, &s, None)
                .unwrap();
            assert_eq!(
                edited,
                viewport::render_checked(&cpu, &cold, &raw, &s, rect, None)
                    .unwrap()
                    .unwrap()
            );
            last = next;
        }
    }
}

#[test]
fn fit_and_native_samples_match_the_direct_filter_at_every_pixel() {
    let (raw, mut s) = source(true);
    let cpu = CpuRenderer::default();
    s.luma_nr = 35.;
    for params in [
        RenderParams::for_region(33, 29, 84, 72),
        RenderParams::for_max_dim(&raw, 60),
    ] {
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        let get = |s: &DevelopSettings, c: &Calibration| {
            // Exercise large Fit logic on a small image. The size gate is tested separately.
            let Some(ManualNr::Blend(pixels)) = cache_global(&head, &raw, s, c, None).unwrap()
            else {
                panic!("expected filtered pixels")
            };
            let copy = head.clone();
            assert!(copy.preview_filter.filtered.0.lock().unwrap().is_none());
            let direct = ManualNr::prepare(&copy, &raw, s, c, None, None)
                .unwrap()
                .unwrap();
            for (i, p) in pixels.iter().enumerate() {
                assert_eq!(
                    p.map(f32::to_bits),
                    direct
                        .pixel(&copy, i % head.width, i / head.width)
                        .map(f32::to_bits)
                );
            }
            pixels
        };
        let mut calib = cpu.calibration.clone();
        let first = get(&s, &calib);
        s.exposure += 0.5;
        s.shadows += 5.;
        assert!(Arc::ptr_eq(&first, &get(&s, &calib)));
        calib.chroma_nr_strength *= 0.5;
        let recalibrated = get(&s, &calib);
        assert!(!Arc::ptr_eq(&first, &recalibrated));
        s.signed_luminance = !s.signed_luminance;
        let signed = get(&s, &calib);
        assert!(!Arc::ptr_eq(&recalibrated, &signed));
        s.match_xtrans_preview = !s.match_xtrans_preview;
        assert!(!Arc::ptr_eq(&signed, &get(&s, &calib)));
    }
}

#[test]
fn cached_pixels_do_not_cross_versions_or_interfere_with_masks_and_cancellation() {
    let (raw, mut edit) = source(false);
    let cpu = CpuRenderer::default();
    let params = RenderParams::for_region(31, 22, 80, 77);
    edit.edge_demosaic = false;
    let head = cpu
        .working_image_for_settings(&raw, &params, &edit, None)
        .unwrap();
    let cal = &cpu.calibration;
    let get = |s: &DevelopSettings| {
        let Some(ManualNr::Blend(values)) = global(&head, &raw, s, cal, None).unwrap() else {
            panic!("missing filtered values")
        };
        values
    };
    let first = get(&edit);
    let _local = head
        .preview_filter
        .blend
        .prepare(&head, &raw, &edit, cal, None)
        .unwrap();
    assert!(Arc::ptr_eq(&first, &get(&edit)));
    edit.smooth_low_bit_edges = !edit.smooth_low_bit_edges;
    let changed = get(&edit);
    assert!(!Arc::ptr_eq(&first, &changed));
    edit.v2_minor = crate::V2Minor::V2_1;
    let older = get(&edit);
    assert!(!Arc::ptr_eq(&changed, &older));
    let flag = AtomicBool::new(false);
    let cache = &head.preview_filter.filtered;
    let key = Key::new(&raw, &edit, cal);
    assert!(cache
        .get_or_build(&head, key, Some(&flag), || {
            let pass = ManualNr::prepare(&head, &raw, &edit, cal, None, None);
            flag.store(true, Ordering::Relaxed);
            pass
        })
        .is_none());
    assert!(global(&head, &raw, &edit, cal, Some(&flag)).is_none());
    assert!(Arc::ptr_eq(&older, &get(&edit)));
    edit.ai_denoise.enabled = true;
    edit.ai_denoise.amount = 75.;
    assert!(global(&head, &raw, &edit, cal, None).unwrap().is_none());
    assert!(Arc::ptr_eq(&older, &retained(&head)));
}

#[test]
fn only_large_fit_and_bounded_native_windows_get_a_copy() {
    let limit = preview_nr::Cache::MAX_PYRAMID_PIXELS;
    assert!(!fits(limit, 4, true));
    assert!(fits(limit + 1, 4, true));
    assert!(fits(2160 * 1440, 4, true));
    assert!(fits(2204 * 1364, 1, false));
    for ds in [1, 4] {
        assert!(fits(MAX_PIXELS, ds, false));
        assert!(!fits(MAX_PIXELS + 1, ds, false));
    }
    assert!(!fits(512 * 512, 1, true));
    let (raw, s) = source(false);
    let cpu = CpuRenderer::default();
    for params in [RenderParams::full(), RenderParams::for_max_dim(&raw, 80)] {
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        cpu.render_working(&head, &raw, &s, None).unwrap();
        assert!(head.preview_filter.filtered.0.lock().unwrap().is_none());
    }
}
