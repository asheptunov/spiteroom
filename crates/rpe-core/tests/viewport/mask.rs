use super::*;
use rpe_core::render::{render_mask_preview, OutputTransform};

fn edited() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.luma_nr = 68.;
    s.color_nr = 35.;
    s.set_adaptive_tone(true);
    s.shadows = 60.;
    s.highlights = -45.;
    s.orientation = Some(Orientation::Rotate90);
    let mut m = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.04, 0.25],
        end: [0.86, 0.58],
    });
    m.adjustments.exposure = 0.3;
    m.opacity = 0.75;
    s.masks.push(m.clone());
    m.components[0].range = Some(RangeMask {
        low: 0.1,
        high: 0.72,
        feather: 0.45,
        ..Default::default()
    });
    m.components[0].anchor = Some(Crop {
        angle: 7.,
        ..Default::default()
    });
    m.adjustments.noise = 31.;
    m.adjustments.sharpness = 48.;
    s.masks.push(m);
    s
}

fn check(raw: &DecodedRaw, s: &DevelopSettings, convert: Option<&OutputTransform<'_>>) {
    let cpu = CpuRenderer::default();
    let full = cpu
        .working_image_for_settings(raw, &RenderParams::full(), s, None)
        .unwrap();
    let expected = render_mask_preview(&cpu, &full, raw, s, 1, convert, None)
        .unwrap()
        .unwrap();
    let (w, h) = viewport::full_size(raw, s);
    assert!(expected.coverage.coverage.iter().any(|&v| v > 0.));
    for window in [
        (0, 0, 9, 17),
        (w / 2 - 8, h / 2 - 7, 23, 18),
        (w - 19, h - 16, 19, 16),
    ] {
        let head = cpu
            .working_image_for_settings(raw, &viewport::params(raw, s, window).unwrap(), s, None)
            .unwrap();
        let p = viewport::render_mask_checked(&cpu, &head, raw, s, (window, 1), convert, None)
            .unwrap()
            .unwrap();
        compare_rows(&expected.image, &p.image, window);
        assert_eq!(p.screen.is_some(), convert.is_some());
        if let Some(device) = p.screen {
            compare_rows(expected.screen.as_ref().unwrap(), &device, window);
        }
        let (x, y, width, height) = window;
        assert_eq!((p.coverage.width, p.coverage.height), (width, height));
        for (j, row) in p.coverage.coverage.chunks_exact(width).enumerate() {
            let i = (y + j) * w + x;
            assert_eq!(
                row,
                &expected.coverage.coverage[i..i + width],
                "row {j} of {window:?}"
            );
        }
    }
}

fn transform(src: &[f32], dst: &mut [f32]) -> rpe_core::Result<()> {
    for (x, y) in src.iter().zip(dst) {
        *y = x * x;
    }
    Ok(())
}

#[test]
fn selected_range_and_native_noise_match_whole_output_through_geometry() {
    let mut raw = mosaic();
    let mut s = edited();
    for exif in [1, 3, 5, 6, 8] {
        raw.metadata.orientation = Orientation::from_exif(exif);
        s.masks[1].adjustments.blend_noise = exif % 2 == 1;
        s.crop = None;
        check(&raw, &s, None);
        s.crop = Some(Crop {
            x: 0.06,
            y: 0.05,
            width: 0.85,
            height: 0.88,
            angle: -19.2,
        });
        check(&raw, &s, Some(&transform));
    }
}

#[test]
fn selected_brush_and_inactive_range_match_whole_coverage() {
    let mut raw = mosaic();
    raw.metadata.cfa_pattern = rpe_core::test_support::XTRANS.into();
    raw.metadata.black_levels = vec![100.; 36];
    let mut s = edited();
    s.set_edge_demosaic(true);
    s.crop = Some(Crop {
        x: 0.1,
        y: 0.08,
        width: 0.8,
        height: 0.83,
        angle: 7.1,
    });
    s.masks[1].components[0].geometry = MaskGeometry::Brush {
        strokes: vec![BrushStroke {
            points: [[0.22, 0.5], [0.8, 0.42]]
                .map(|pos| rpe_core::StrokePoint { pos, pressure: 1. })
                .to_vec(),
            size: 0.2,
            feather: 0.25,
            flow: 0.6,
            density: 0.9,
            erase: false,
            auto_mask: false,
        }],
    };
    check(&raw, &s, Some(&transform));
    s.masks[1].adjustments = Default::default();
    for conversion in [None, Some(&transform as &OutputTransform<'_>)] {
        check(&raw, &s, conversion);
    }
}

#[test]
fn native_coverage_rejects_invalid_selections_and_old_or_cancelled_frames() {
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    let s = edited();
    let w = (2, 5, 19, 12);
    let head = cpu
        .working_image_for_settings(&raw, &viewport::params(&raw, &s, w).unwrap(), &s, None)
        .unwrap();
    let cancel = AtomicBool::new(false);
    let render =
        |w, i| viewport::render_mask_checked(&cpu, &head, &raw, &s, (w, i), None, Some(&cancel));
    assert!(render(w, 2).is_err());
    assert!(render((88, 104, 8, 9), 1).is_err());
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(render(w, 1).unwrap().is_none());
}

#[test]
fn native_luminance_replays_color_and_mask_drags_across_sources_and_zoom() {
    let cpu = CpuRenderer::default();
    let mut cache = viewport::NativeHeadCache::default();
    let window = (41, 71, 23, 18);
    for pattern in ["RGGB", rpe_core::test_support::XTRANS] {
        let mut raw = mosaic();
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.black_levels = vec![1024.; pattern.len()];
        for offset in [0, 1057] {
            let mut source = raw.clone();
            for v in &mut source.samples {
                *v = v.saturating_add(offset);
            }
            let source = std::sync::Arc::new(source);
            let mut s = edited();
            s.set_edge_demosaic(true);
            let params = viewport::params(&source, &s, window).unwrap();
            let head = cache.prepare(&cpu, &source, &params, &s, None).unwrap();
            let check = |edit: &DevelopSettings| {
                assert_eq!(viewport::params(&source, edit, window), Some(params));
                let patch = viewport::render_mask_checked(
                    &cpu,
                    head,
                    &source,
                    edit,
                    (window, 1),
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
                let fresh = cpu
                    .working_image_for_settings(&source, &params, edit, None)
                    .unwrap();
                let reference = viewport::render_mask_checked(
                    &cpu,
                    &fresh,
                    &source,
                    edit,
                    (window, 1),
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
                assert_eq!(patch.coverage.coverage, reference.coverage.coverage);
                assert_eq!(patch.image, reference.image);
                let full = cpu.render(&source, edit, &RenderParams::full()).unwrap();
                compare_rows(&full.image, &patch.image, window);
            };
            check(&s);
            let mut color = s.clone();
            color.color_nr = 72.;
            color.masks[1].adjustments.noise = s.luma_nr;
            color.masks[0].adjustments.exposure = -0.5;
            check(&color);
            let fit = RenderParams {
                downsample: 3,
                region: None,
            };
            let preview = cpu
                .working_image_for_settings(&source, &fit, &s, None)
                .unwrap();
            assert_eq!(
                cpu.render_working(&preview, &source, &color, None).unwrap(),
                cpu.render(&source, &color, &fit).unwrap().image
            );
            let mut luma = color.clone();
            luma.luma_nr = 91.;
            luma.luma_detail = 13.;
            luma.luma_contrast = 27.;
            rayon::join(|| check(&color), || check(&luma));
            check(&s);
        }
    }
}
