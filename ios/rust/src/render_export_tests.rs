use super::*;
use rpe_core::{
    color, develop::RasterSource, Crop, LocalAdjustments, Mask, MaskGeometry, Orientation,
    RenderParams, Renderer,
};

fn raw() -> Arc<DecodedRaw> {
    let (width, height) = (702, 618);
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Export","orientation":"Rotate90","width":width,"height":height,
        "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "crop_area":[4,6,695,609],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    Arc::new(DecodedRaw {
        width,
        height,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        samples: (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                ((x * 73 + y * 123 + x * y * 47) % 29417) as u16
            })
            .collect(),
    })
}

#[test]
fn jpeg_matches_desktop_with_rotated_crop_and_two_saved_raster_masks() {
    let raw = raw();
    let renderer = CpuRenderer::default();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = 0.35;
    settings.sharpen.amount = 35.0;
    settings.crop = Some(Crop {
        x: 0.03,
        y: 0.04,
        width: 0.94,
        height: 0.92,
        angle: 2.1,
    });
    settings.orientation = Some(Orientation::Rotate180);
    for (source, exposure) in [
        (RasterSource::Subject, 0.6),
        (RasterSource::Background, -0.4),
    ] {
        let mask = if source == RasterSource::Subject {
            MaskGeometry::raster_from_coverage_with_source(
                3,
                2,
                &[0.0, 1.0, 0.6, 0.2, 0.4, 0.9],
                Some(source),
            )
        } else {
            MaskGeometry::raster_from_coverage_inverted_with_source(
                3,
                2,
                &[0.0, 1.0, 0.6, 0.2, 0.4, 0.9],
                Some(source),
            )
        };
        let mut mask = Mask::from_geometry(mask);
        mask.adjustments = LocalAdjustments {
            exposure,
            ..Default::default()
        };
        settings.masks.push(mask);
    }
    let desktop = renderer
        .render(&raw, &settings, &RenderParams::full())
        .unwrap()
        .image;
    let expected =
        rpe_core::export::encode_profiled_jpeg(&desktop, 87, srgb_profile().unwrap()).unwrap();
    let output = render(
        &renderer,
        &raw,
        &settings,
        None,
        "photo.ARW",
        87,
        &AtomicBool::default(),
        |_| {},
    )
    .unwrap();
    let actual_size = image::image_dimensions(output.path()).unwrap();
    let oriented_size = viewport::full_size(
        &raw,
        &DevelopSettings {
            orientation: settings.orientation,
            ..Default::default()
        },
    );
    let (expected_width, expected_height) = rpe_core::geometry::crop_output_size(
        oriented_size.0,
        oriented_size.1,
        settings.crop.as_ref(),
    );
    assert_eq!(actual_size, (expected_width as u32, expected_height as u32));
    assert_profiled_export(output.path(), &expected);
    assert_eq!(output.path().file_name().unwrap(), "photo.jpg");
    let path = output.path().to_path_buf();
    drop(output);
    assert!(!path.exists());
}

fn auto_mask_recipe() -> DevelopSettings {
    use rpe_core::{BrushStroke, StrokePoint};
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.sharpen.amount = 30.;
    s.exposure = 0.35;
    let make_stroke = |start, end, erase| BrushStroke {
        points: [start, end]
            .map(|pos| StrokePoint { pos, pressure: 1. })
            .to_vec(),
        size: 0.035,
        feather: 0.35,
        flow: 0.6,
        density: 0.9,
        erase,
        auto_mask: true,
    };
    let mut mask = Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![
            make_stroke([0.06, 0.12], [0.96, 0.95], false),
            make_stroke([0.96, 0.95], [0.2, 0.3], true),
        ],
    });
    mask.adjustments.exposure = 1.0;
    mask.components[0].anchor = Some(Crop::default());
    s.masks.push(mask);
    s.crop = Some(Crop {
        x: 0.02,
        y: 0.03,
        width: 0.95,
        height: 0.92,
        angle: 2.1,
    });
    serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap()
}

#[test]
fn tiled_jpeg_matches_desktop_with_persisted_auto_mask_brush() {
    let raw = raw();
    let cpu = CpuRenderer::default();
    let settings = auto_mask_recipe();
    let desktop = cpu
        .render(&raw, &settings, &RenderParams::full())
        .unwrap()
        .image;
    let expected =
        rpe_core::export::encode_profiled_jpeg(&desktop, 87, srgb_profile().unwrap()).unwrap();
    let output = render(
        &cpu,
        &raw,
        &settings,
        None,
        "auto-mask.ARW",
        87,
        &AtomicBool::default(),
        |_| {},
    )
    .unwrap();
    assert_profiled_export(output.path(), &expected);
}

#[test]
fn cancellation_during_render_does_not_publish_a_jpeg() {
    let raw = raw();
    let cancel = AtomicBool::default();
    let result = render(
        &CpuRenderer::default(),
        &raw,
        &DevelopSettings::default(),
        None,
        "cancel.ARW",
        100,
        &cancel,
        |_| cancel.store(true, Ordering::Relaxed),
    );
    assert!(result.is_err());
}

#[test]
fn cancellation_during_encoding_does_not_publish_a_jpeg() {
    let raw = raw();
    let cancel = AtomicBool::default();
    let result = render(
        &CpuRenderer::default(),
        &raw,
        &DevelopSettings::default(),
        None,
        "cancel.ARW",
        100,
        &cancel,
        |value| {
            if value > 0.9 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(result.is_err());
}

#[test]
#[ignore = "requires 50 MP samples/DSC00121.ARW"]
fn fifty_megapixel_export_matches_desktop() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let raw = Arc::new(rpe_core::raw::decode_editable(&path, 0).unwrap());
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = 0.75;
    settings.contrast = -20.0;
    let renderer = CpuRenderer::default();
    crate::render::log_footprint("50mp_before_export");
    let started = std::time::Instant::now();
    let output = render(
        &renderer,
        &raw,
        &settings,
        None,
        "photo.ARW",
        100,
        &AtomicBool::default(),
        |_| {},
    )
    .unwrap();
    crate::render::log_footprint("50mp_after_export");
    eprintln!("50 MP export elapsed: {:?}", started.elapsed());
    let desktop = renderer
        .render(&raw, &settings, &RenderParams::full())
        .unwrap()
        .image;
    let expected =
        rpe_core::export::encode_profiled_jpeg(&desktop, 100, srgb_profile().unwrap()).unwrap();
    assert_profiled_export(output.path(), &expected);
    crate::render::log_footprint("50mp_after_desktop");
}

#[test]
#[ignore = "requires 50 MP samples/DSC00121.ARW"]
fn fifty_megapixel_auto_mask_export_matches_desktop() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let raw = Arc::new(rpe_core::raw::decode_editable(&path, 0).unwrap());
    let mut settings = auto_mask_recipe();
    // Exercise the complete 50 MP native frame.
    settings.crop = None;
    let cpu = CpuRenderer::default();
    crate::render::log_footprint("50mp_auto_mask_before_export");
    let started = std::time::Instant::now();
    let output = render(
        &cpu,
        &raw,
        &settings,
        None,
        "auto-mask.ARW",
        100,
        &AtomicBool::default(),
        |_| {},
    )
    .unwrap();
    crate::render::log_footprint("50mp_auto_mask_after_export");
    eprintln!("50 MP Auto Mask export elapsed: {:?}", started.elapsed());
    let desktop = cpu
        .render(&raw, &settings, &RenderParams::full())
        .unwrap()
        .image;
    let expected =
        rpe_core::export::encode_profiled_jpeg(&desktop, 100, srgb_profile().unwrap()).unwrap();
    assert_profiled_export(output.path(), &expected);
    crate::render::log_footprint("50mp_auto_mask_after_desktop");
}

#[test]
fn startup_reclaims_unpublished_jobs_and_keeps_recent_share_handoffs() {
    let root = tempfile::tempdir().unwrap();
    let unpublished = root.path().join("job-abandoned");
    let shared = root.path().join("job-sharing");
    let unrelated = root.path().join("other");
    for path in [&unpublished, &shared, &unrelated] {
        std::fs::create_dir(path).unwrap();
    }
    File::create(shared.join("shared")).unwrap();
    recover_in(root.path()).unwrap();
    assert!(!unpublished.exists());
    assert!(shared.exists());
    assert!(unrelated.exists());
}

#[test]
fn truncated_rgb_spool_records_the_read_error() {
    let file = tempfile::tempfile().unwrap();
    let view = SpoolView::new(file, 8, 8, &|_| {});
    let target = tempfile::tempfile().unwrap();
    let cancel = AtomicBool::default();
    let mut writer = CancelWriter {
        writer: BufWriter::new(target),
        cancel: &cancel,
        failed: &view.failed,
    };
    let result = JpegEncoder::new_with_quality(&mut writer, 100).encode_image(&view);
    assert!(result.is_err());
    let error = view.error.borrow_mut().take().unwrap();
    assert!(error.contains("failed to fill whole buffer"), "{error}");
}

fn assert_profiled_export(path: &Path, expected: &[u8]) {
    use image::{codecs::jpeg::JpegDecoder, ImageDecoder};
    let actual = std::fs::read(path).unwrap();
    assert!(
        actual == expected,
        "Encoded JPEG differs from desktop ({} vs {} bytes; first difference at {:?})",
        actual.len(),
        expected.len(),
        actual.iter().zip(expected).position(|(a, b)| a != b)
    );
    let mut decoder = JpegDecoder::new(std::io::Cursor::new(actual)).unwrap();
    assert_eq!(
        decoder.icc_profile().unwrap(),
        Some(srgb_profile().unwrap())
    );
    assert_eq!(decoder.exif_metadata().unwrap(), None);
}

#[test]
fn ai_denoise_never_exports_ordinary_raw() {
    let mut settings = DevelopSettings::default();
    settings.ai_denoise.enabled = true;
    settings.ai_denoise.amount = 50.;
    let result = render(
        &CpuRenderer::default(),
        &raw(),
        &settings,
        None,
        "ai.ARW",
        100,
        &AtomicBool::default(),
        |_| panic!("export must stop before rendering"),
    );
    assert!(matches!(result, Err(error) if error.contains("AI denoise result unavailable")));
}

#[test]
fn transferred_ai_denoise_matches_desktop_native_and_jpeg() {
    use rpe_catalog::denoise_attachment as attachment;
    use rpe_core::{render::camera_dimensions, AiPlate};
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.raw");
    std::fs::write(&original, b"generated synthetic source").unwrap();
    let catalog = directory.path().join("Library.rpedb");
    let source = crate::render_denoise::Source::new(&original, Some(&catalog), 1);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let mut raw = raw();
    Arc::get_mut(&mut raw).unwrap().metadata.wb_coeffs = [1.8, 1., 1.35, 1.];
    let cpu = CpuRenderer::default();
    let (w, h) = camera_dimensions(&raw);
    let plate = AiPlate::new(
        w,
        h,
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                [
                    4000 + ((x * 13 + y * 17) % 1000) as u16,
                    5000 + ((x * 23 + y * 29) % 1000) as u16,
                    6000 + ((x * 31 + y * 37) % 1000) as u16,
                ]
            })
            .collect(),
    )
    .unwrap();
    let cancel = AtomicBool::default();
    for modern in [false, true] {
        let mut settings = auto_mask_recipe();
        settings.ai_denoise.enabled = true;
        settings.ai_denoise.amount = 55.;
        settings.orientation = Some(Orientation::Rotate180);
        settings.highlights = -18.;
        settings.shadows = 12.;
        settings.dehaze = 8.;
        settings.saturation = 13.;
        settings.white_balance = settings.white_balance.with_temperature(6300.);
        if modern {
            settings.ai_denoise.prior_manual = Some([0., 0.]);
            settings.ai_denoise.input_version = rpe_core::V2Minor::V2_1;
            settings.color_nr = 20.;
            settings.luma_nr = 30.;
        }
        let identity = attachment::Identity::for_settings(&hash, 1, &raw, &settings);
        assert!(
            !identity.lens,
            "checkbox without lens opcodes must match desktop"
        );
        let path = attachment::path(&catalog, identity).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = Vec::new();
        attachment::write(&mut bytes, identity, &plate).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let desktop = cpu
            .render_with_ai_plate(&raw, &settings, &RenderParams::full(), Some(plate.clone()))
            .unwrap()
            .image;
        let mut native =
            crate::render_denoise::Native::open(&source, &cpu, &raw, &settings, &cancel).unwrap();
        let (x, y, ww, hh) = (330, 420, 110, 105);
        let window = native
            .render(&cpu, (x, y, ww, hh), None, &cancel)
            .unwrap()
            .unwrap();
        for j in 0..hh {
            assert_eq!(
                window.rgba[j * ww * 4..(j + 1) * ww * 4],
                desktop.rgba
                    [((y + j) * desktop.width + x) * 4..((y + j) * desktop.width + x + ww) * 4],
                "modern={modern}, row={j}"
            );
        }
        let expected =
            rpe_core::export::encode_profiled_jpeg(&desktop, 87, srgb_profile().unwrap()).unwrap();
        let output = render(
            &cpu,
            &raw,
            &settings,
            Some(&source),
            "photo.raw",
            87,
            &cancel,
            |_| {},
        )
        .unwrap();
        assert_profiled_export(output.path(), &expected);
        let wrong_frame = crate::render_denoise::Source::new(&original, Some(&catalog), 2);
        assert!(
            crate::render_denoise::Native::open(&wrong_frame, &cpu, &raw, &settings, &cancel)
                .is_err()
        );
        let stopped = AtomicBool::new(true);
        assert!(
            crate::render_denoise::Native::open(&source, &cpu, &raw, &settings, &stopped).is_err()
        );
        assert!(render(
            &cpu,
            &raw,
            &settings,
            Some(&source),
            "photo.raw",
            87,
            &stopped,
            |_| panic!("cancelled export produced progress")
        )
        .is_err());
        if modern {
            let during_setup = AtomicBool::default();
            assert!(render(
                &cpu,
                &raw,
                &settings,
                Some(&source),
                "photo.raw",
                87,
                &during_setup,
                |progress| {
                    assert!(
                        progress > 0. && progress < 0.2,
                        "expected guide-band progress before tile rendering"
                    );
                    during_setup.store(true, Ordering::Relaxed);
                }
            )
            .is_err());
            assert!(during_setup.load(Ordering::Relaxed));
        }
        // Damage the last strip while requesting a native area in the first.
        let last = bytes.len() - 1;
        bytes[last] ^= 0x80;
        std::fs::write(&path, bytes).unwrap();
        assert!(
            crate::render_denoise::Native::open(&source, &cpu, &raw, &settings, &cancel).is_err()
        );
        assert!(render(
            &cpu,
            &raw,
            &settings,
            Some(&source),
            "photo.raw",
            87,
            &cancel,
            |_| panic!("corrupt result reached export")
        )
        .is_err());
    }
}

#[test]
fn catalog_export_names_use_resolved_original_and_roll_frame() {
    let resolved = std::path::Path::new("/private/Originals/hash/New name.dng");
    assert_eq!(
        source_name(resolved, 0, true, "Old name.dng"),
        "New name.jpg"
    );
    assert_eq!(
        source_name(resolved, 3, true, "Old name.dng#3"),
        "New name-3.jpg"
    );
    assert_eq!(
        source_name(resolved, 0, false, "Preview.dng"),
        "Preview.dng"
    );
}

#[test]
fn fit_native_and_export_pin_same_result_through_atomic_replacement() {
    use rpe_catalog::denoise_attachment as attachment;
    use rpe_core::{
        render::{bounded_preview::BoundedPreview, camera_dimensions},
        AiPlate,
    };
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("photo.raw");
    std::fs::write(&original, b"synthetic original").unwrap();
    let catalog = dir.path().join("Library.rpedb");
    let source = crate::render_denoise::Source::new(&original, Some(&catalog), 0);
    let raw = raw();
    let (w, h) = camera_dimensions(&raw);
    let old = AiPlate::new(w, h, vec![[4000, 5000, 6000]; w * h]).unwrap();
    let replacement = AiPlate::new(w, h, vec![[12000, 16000, 20000]; w * h]).unwrap();
    let cancel = AtomicBool::default();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.ai_denoise.enabled = true;
    settings.ai_denoise.amount = 100.;
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let identity = attachment::Identity::for_settings(&hash, 0, &raw, &settings);
    let path = attachment::path(&catalog, identity).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    attachment::write(&mut File::create(&path).unwrap(), identity, &old).unwrap();
    let cpu = CpuRenderer::default();
    let mut fit = BoundedPreview::new(256, 256 * 256).unwrap();
    let head =
        crate::render_denoise::prepare(&source, &mut fit, &cpu, &raw, &settings, &cancel).unwrap();
    let fit_pixels = fit
        .render(&cpu, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    // Simulate a desktop handoff publishing a different valid result with the same identity.
    let new_path = path.with_extension("staged");
    attachment::write(
        &mut File::create(&new_path).unwrap(),
        identity,
        &replacement,
    )
    .unwrap();
    std::fs::rename(&new_path, &path).unwrap();
    let rebuilt =
        crate::render_denoise::prepare(&source, &mut fit, &cpu, &raw, &settings, &cancel).unwrap();
    assert_eq!(
        fit.render(&cpu, &rebuilt, &raw, &settings, None)
            .unwrap()
            .unwrap()
            .rgba,
        fit_pixels.rgba
    );
    let desktop = cpu
        .render_with_ai_plate(&raw, &settings, &RenderParams::full(), Some(old))
        .unwrap()
        .image;
    let mut native =
        crate::render_denoise::Native::open(&source, &cpu, &raw, &settings, &cancel).unwrap();
    let (x, y, tw, th) = (10, 20, 77, 83);
    let tile = native
        .render(&cpu, (x, y, tw, th), None, &cancel)
        .unwrap()
        .unwrap();
    for j in 0..th {
        let start = ((y + j) * desktop.width + x) * 4;
        assert_eq!(
            &tile.rgba[j * tw * 4..(j + 1) * tw * 4],
            &desktop.rgba[start..start + tw * 4]
        );
    }
    let expected =
        rpe_core::export::encode_profiled_jpeg(&desktop, 87, srgb_profile().unwrap()).unwrap();
    let output = render(
        &cpu,
        &raw,
        &settings,
        Some(&source),
        "photo.raw",
        87,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_profiled_export(output.path(), &expected);
    let reopened = crate::render_denoise::Source::new(&original, Some(&catalog), 0);
    let head = crate::render_denoise::prepare(&reopened, &mut fit, &cpu, &raw, &settings, &cancel)
        .unwrap();
    assert_ne!(
        fit.render(&cpu, &head, &raw, &settings, None)
            .unwrap()
            .unwrap()
            .rgba,
        fit_pixels.rgba
    );
}
