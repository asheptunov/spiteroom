use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rpe_core::{
    raw::decode_editable, render::viewport, CpuRenderer, DevelopSettings, RenderParams, Renderer,
};

#[path = "../src/render.rs"]
mod render;
#[path = "../src/render_denoise.rs"]
mod render_denoise;
use render::{Detail, DetailKey, Preview, RenderWorker, DETAIL_TILE_SIDE};

fn log(message: &str) {
    eprintln!("{message}");
}

#[test]
#[ignore = "requires samples/DSC00121.ARW from scripts/fetch-sample.sh"]
fn settles_edits_and_renders_exact_native_tiles() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let worker = RenderWorker::spawn(path.clone(), eframe::egui::Context::default());
    let cold = fit(&worker);
    assert_eq!(cold.id, 0);
    assert!(!cold.interactive);
    assert!(cold.supports_reduced_detail);
    assert_eq!((cold.full_width, cold.full_height), (8640, 5760));
    assert_eq!((cold.width, cold.height), (2160, 1440));
    assert!(cold.timing.cold_ms.is_some());

    let native = DetailKey {
        window: (2048, 1536, DETAIL_TILE_SIDE, DETAIL_TILE_SIDE),
        scale: 1,
    };
    let reduced = DetailKey {
        window: (2048, 1024, DETAIL_TILE_SIDE * 2, DETAIL_TILE_SIDE * 2),
        scale: 2,
    };
    let stale = worker.request_tiles(0, &[native]);
    let (exposure, contrast) = (0.75, -20.0);
    let mut recipe = edit(exposure, contrast);
    use rpe_core::develop::controls::Adjustment;
    assert!(cold.as_shot.0 > 2000.0);
    let as_shot = cold.as_shot;
    drop(cold);
    Adjustment::Highlights.set(&mut recipe, -25.0, as_shot);
    Adjustment::Shadows.set(&mut recipe, 30.0, as_shot);
    Adjustment::Whites.set(&mut recipe, 15.0, as_shot);
    Adjustment::Blacks.set(&mut recipe, -10.0, as_shot);
    Adjustment::Temperature.set(&mut recipe, as_shot.0 + 320.0, as_shot);
    Adjustment::Tint.set(&mut recipe, as_shot.1 + 8.0, as_shot);
    Adjustment::Vibrance.set(&mut recipe, 20.0, as_shot);
    Adjustment::Saturation.set(&mut recipe, -5.0, as_shot);
    use rpe_core::develop::{ColorGrade, GradeWheel};
    recipe.color_grade = ColorGrade {
        shadows: GradeWheel {
            hue: 220.0,
            sat: 24.0,
            luma: -8.0,
        },
        midtones: GradeWheel {
            hue: 140.0,
            sat: 12.0,
            luma: 3.0,
        },
        highlights: GradeWheel {
            hue: 40.0,
            sat: 18.0,
            luma: 6.0,
        },
        global: GradeWheel {
            hue: 15.0,
            sat: 7.0,
            luma: -2.0,
        },
        blending: 72.0,
        balance: -17.0,
    };
    let recipe = DevelopSettings::from_json(&recipe.to_json().unwrap()).unwrap();
    let edit_id = worker.submit(recipe.clone());
    let fast = fit(&worker);
    assert_eq!(
        (fast.id, fast.exposure, fast.contrast),
        (edit_id, exposure, contrast)
    );
    assert!(fast.interactive);
    assert_eq!((fast.width, fast.height), (1080, 720));
    assert!(fast.timing.slider_ms.is_some());

    let settled = fit(&worker);
    assert_eq!(settled.id, edit_id);
    assert!(!settled.interactive);
    assert_eq!(settled.timing.issued_at, fast.timing.issued_at);
    assert_eq!((settled.width, settled.height), (2160, 1440));
    assert!(worker.try_recv_detail().is_none());

    let exact_id = worker.submit_final(recipe.clone());
    let exact = fit(&worker);
    assert_eq!(exact.id, exact_id);
    assert_eq!(exact.rgba, settled.rgba);
    drop((settled, exact));

    worker.request_tiles(exact_id, &[native]);
    worker.clear_detail();
    let requested = worker.request_tiles(exact_id, &[reduced, native]);
    let reduced_patch = poll(|| worker.try_recv_detail());
    let native_patch = poll(|| worker.try_recv_detail());
    for (patch, key) in [(&reduced_patch, reduced), (&native_patch, native)] {
        assert!(patch.has_pixels());
        assert!(patch.issued_at.elapsed().as_secs_f64() * 1000.0 >= patch.elapsed_ms);
        assert_ne!(patch.id, stale);
        assert_eq!(
            (patch.id, patch.edit_id, patch.key),
            (requested, exact_id, key)
        );
        assert_eq!(
            (patch.width, patch.height),
            (DETAIL_TILE_SIDE, DETAIL_TILE_SIDE)
        );
    }
    drop(worker);

    assert_tile_references(&path, &reduced_patch, &native_patch, &recipe);
    eprintln!(
        "interactive {:?} ms, peak {:?} MiB, first reduced tile {:.2} ms, native tile {:.2} ms",
        fast.timing.slider_ms,
        fast.timing.peak_mib,
        reduced_patch.elapsed_ms,
        native_patch.elapsed_ms
    );
}

#[test]
#[ignore = "requires samples/DSC00121.ARW from scripts/fetch-sample.sh"]
fn interrupted_generation_cannot_publish_and_fresh_generation_renders() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let lifecycle = spiteroom_ios_bridge::Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let worker = RenderWorker::spawn_scoped(
        path.clone(),
        eframe::egui::Context::default(),
        lifecycle.request().unwrap(),
    );
    assert_eq!(fit(&worker).id, 0);
    worker.submit(edit(0.75, -20.0));
    lifecycle.set_active(false);
    lifecycle.set_active(true);
    poll(|| worker.finished().then_some(()));
    assert!(worker.try_recv().is_none());
    assert!(worker.try_recv_detail().is_none());
    let fresh = RenderWorker::spawn_scoped(
        path,
        eframe::egui::Context::default(),
        lifecycle.request().unwrap(),
    );
    assert_eq!(fit(&fresh).id, 0);
}

#[test]
fn process_and_builtin_profile_changes_match_desktop_full_render() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.dng");
    let mosaic = (0..64 * 48)
        .map(|i| 4000 + (i % 400) as u16 * 30)
        .collect::<Vec<_>>();
    std::fs::write(&path, rpe_core::test_support::mosaic_dng(64, 48, &mosaic)).unwrap();
    let catalog = rpe_catalog::Catalog::open(dir.path().join("catalog.rpedb")).unwrap();
    let asset = rpe_catalog::import::import_files(
        &catalog,
        &[path.clone()],
        rpe_catalog::RollPolicy::First,
    )
    .unwrap()
    .imported[0];
    let legacy = catalog.active_develop_version(asset).unwrap().develop;
    let raw = decode_editable(&path, 0).unwrap();
    let lifecycle = spiteroom_ios_bridge::Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let worker = RenderWorker::spawn_scoped_with_settings(
        path,
        eframe::egui::Context::default(),
        lifecycle.request().unwrap(),
        legacy.clone(),
    );
    let desktop = |settings: &DevelopSettings| {
        CpuRenderer::default()
            .render(&raw, settings, &RenderParams::full())
            .unwrap()
            .image
            .rgba
    };
    assert_eq!(fit(&worker).rgba, desktop(&legacy));
    rpe_catalog::v2_choice::switch(&catalog, asset).unwrap();
    let mut updated = catalog.active_develop_version(asset).unwrap().develop;
    for profile in rpe_core::Profile::ALL {
        updated.set_profile(profile);
        let id = worker.submit_final(updated.clone());
        let frame = fit(&worker);
        assert_eq!(frame.id, id);
        assert_eq!(frame.rgba, desktop(&updated), "profile {profile:?}");
    }
}

fn edit(exposure: f32, contrast: f32) -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = exposure;
    settings.contrast = contrast;
    settings
}

fn fit(worker: &RenderWorker) -> Preview {
    poll(|| worker.try_recv().map(Result::unwrap))
}

fn poll<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "worker timed out"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn assert_tile_references(
    path: &Path,
    reduced: &Detail,
    patch: &Detail,
    settings: &DevelopSettings,
) {
    let raw = decode_editable(path, 0).unwrap();
    let renderer = CpuRenderer::default();
    let direct = renderer
        .render(
            &raw,
            settings,
            &RenderParams {
                region: Some(reduced.key.window),
                downsample: reduced.key.scale,
            },
        )
        .unwrap()
        .image;
    assert_eq!(
        (direct.width, direct.height),
        (reduced.width, reduced.height)
    );
    assert!(
        direct.rgba == reduced.rgba,
        "tile did not match reduced reference"
    );

    let params = viewport::params(&raw, settings, patch.key.window).unwrap();
    let head = renderer
        .working_image_for_settings(&raw, &params, settings, None)
        .unwrap();
    let reference =
        viewport::render_checked(&renderer, &head, &raw, settings, patch.key.window, None)
            .unwrap()
            .unwrap();
    assert_eq!(
        (reference.width, reference.height),
        (patch.key.window.2, patch.key.window.3)
    );
    assert_eq!(reference.rgba.len(), patch.rgba.len());
    assert!(
        reference.rgba == patch.rgba,
        "tile did not match native reference"
    );
}

#[test]
#[ignore = "requires samples/DSC00121.ARW from scripts/fetch-sample.sh"]
fn shutdown_during_raw_open_retires_without_publishing() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let worker = RenderWorker::spawn(path, eframe::egui::Context::default());
    worker.shutdown();
    poll(|| worker.finished().then_some(()));
    assert!(worker.try_recv().is_none());
    assert!(worker.try_recv_detail().is_none());
}

#[test]
fn cropped_preview_reports_reduced_ineligible_but_renders_native_tile() {
    let directory = tempfile::tempdir().unwrap();
    let raw = directory.path().join("crop.dng");
    std::fs::write(
        &raw,
        rpe_core::test_support::mosaic_dng(256, 192, &vec![8000; 256 * 192]),
    )
    .unwrap();
    let worker = RenderWorker::spawn(raw, eframe::egui::Context::default());
    assert!(fit(&worker).supports_reduced_detail);
    let mut settings = edit(0., 0.);
    settings.crop = Some(rpe_core::Crop {
        x: 0.2,
        y: 0.2,
        width: 0.5,
        height: 0.5,
        angle: 8.0,
    });
    let id = worker.submit_final(settings);
    let settled = fit(&worker);
    assert_eq!(settled.id, id);
    assert!(!settled.supports_reduced_detail);
    let key = DetailKey {
        window: (0, 0, settled.full_width, settled.full_height),
        scale: 1,
    };
    worker.request_tiles(id, &[key]);
    let tile = poll(|| worker.try_recv_detail());
    assert!(
        tile.has_pixels(),
        "cropped recipe must still render native detail"
    );
    assert_eq!(
        (tile.width, tile.height),
        (settled.full_width, settled.full_height)
    );
}

#[test]
#[ignore = "requires samples/DSC00121.ARW from scripts/fetch-sample.sh"]
fn auto_mask_native_and_reduced_tiles_discard_stale_generation() {
    use rpe_core::{BrushStroke, Mask, MaskGeometry, StrokePoint};
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let worker = RenderWorker::spawn(path.clone(), eframe::egui::Context::default());
    assert_eq!(fit(&worker).id, 0);
    let native = DetailKey {
        window: (4096, 2560, DETAIL_TILE_SIDE, DETAIL_TILE_SIDE),
        scale: 1,
    };
    let reduced = DetailKey {
        window: (4096, 2048, DETAIL_TILE_SIDE * 2, DETAIL_TILE_SIDE * 2),
        scale: 2,
    };
    let stale = worker.request_tiles(0, &[native]);
    let mut recipe = edit(0.4, -10.);
    let mut mask = Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![BrushStroke {
            points: [[0.04, 0.06], [0.95, 0.95]]
                .map(|pos| StrokePoint { pos, pressure: 1. })
                .to_vec(),
            size: 0.035,
            feather: 0.5,
            flow: 0.8,
            density: 1.0,
            erase: false,
            auto_mask: true,
        }],
    });
    mask.adjustments.exposure = 0.9;
    recipe.masks.push(mask);
    let recipe = DevelopSettings::from_json(&recipe.to_json().unwrap()).unwrap();
    let id = worker.submit_final(recipe.clone());
    let settled = fit(&worker);
    assert_eq!(settled.id, id);
    assert!(settled.supports_reduced_detail);
    let requested = worker.request_tiles(id, &[reduced, native]);
    let reduced_patch = poll(|| worker.try_recv_detail());
    let native_patch = poll(|| worker.try_recv_detail());
    for (tile, key) in [(&reduced_patch, reduced), (&native_patch, native)] {
        assert!(tile.has_pixels());
        assert_ne!(tile.id, stale);
        assert_eq!((tile.id, tile.edit_id, tile.key), (requested, id, key));
    }
    render::log_footprint("50mp_auto_mask_after_detail");
    eprintln!(
        "50 MP Auto Mask tiles: reduced {:.2} ms, native {:.2} ms",
        reduced_patch.elapsed_ms, native_patch.elapsed_ms
    );
    drop((settled, worker));

    let raw = decode_editable(&path, 0).unwrap();
    let cpu = CpuRenderer::default();
    for tile in [reduced_patch, native_patch] {
        let ds = tile.key.scale;
        let full = cpu
            .render(
                &raw,
                &recipe,
                &RenderParams {
                    region: None,
                    downsample: ds,
                },
            )
            .unwrap()
            .image;
        let (x, y, _, _) = tile.key.window;
        for (j, row) in tile.rgba.chunks_exact(tile.width * 4).enumerate() {
            let i = ((y / ds + j) * full.width + x / ds) * 4;
            assert_eq!(row, &full.rgba[i..i + tile.width * 4]);
        }
    }
}

#[test]
fn selected_range_coverage_is_paired_with_the_latest_fit_and_crop() {
    use rpe_core::develop::{Mask, MaskGeometry, RangeMask};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("range.dng");
    let pixels: Vec<u16> = (0..256 * 192)
        .map(|i| ((i % 256) * 200 + 500) as u16)
        .collect();
    std::fs::write(&path, rpe_core::test_support::mosaic_dng(256, 192, &pixels)).unwrap();
    let worker = RenderWorker::spawn(path, eframe::egui::Context::default());
    assert!(fit(&worker).mask_coverage.is_none());
    let mut settings = edit(0., 0.);
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0., 0.],
        max: [1., 1.],
        feather: 0.,
    });
    mask.components[0].range = Some(RangeMask {
        low: 0.4,
        high: 0.7,
        feather: 0.,
        ..Default::default()
    });
    settings.masks.push(mask);
    settings.crop = Some(rpe_core::Crop {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        angle: 7.,
    });
    let id = worker.submit_fit(settings.clone(), false, Some(0));
    let shown = fit(&worker);
    assert_eq!(shown.id, id);
    let (index, coverage) = shown.mask_coverage.unwrap();
    assert_eq!(index, 0);
    assert_eq!(
        (coverage.width, coverage.height),
        (shown.width, shown.height)
    );
    assert!(coverage.coverage.iter().any(|&x| x > 0.9));
    assert!(coverage.coverage.iter().any(|&x| x < 0.1));
    let id = worker.submit_final(settings);
    let shown_without = fit(&worker);
    assert_eq!(shown_without.id, id);
    assert_eq!(shown.rgba, shown_without.rgba);
    assert!(shown_without.mask_coverage.is_none());
}

#[test]
fn auto_mask_edge_and_erase_render_with_bounded_fit_coverage() {
    use rpe_core::develop::{BrushStroke, Mask, MaskGeometry, StrokePoint};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("edge.dng");
    let pixels: Vec<u16> = (0..256 * 192)
        .map(|i| if i % 256 < 128 { 512 } else { 32_000 })
        .collect();
    std::fs::write(&path, rpe_core::test_support::mosaic_dng(256, 192, &pixels)).unwrap();
    let worker = RenderWorker::spawn(path, eframe::egui::Context::default());
    let base = fit(&worker);
    assert!(base.supports_native_detail);
    let brush = BrushStroke {
        points: vec![
            StrokePoint {
                pos: [0.35, 0.5],
                pressure: 1.,
            },
            StrokePoint {
                pos: [0.65, 0.5],
                pressure: 1.,
            },
        ],
        size: 0.2,
        feather: 0.,
        flow: 1.,
        density: 1.,
        erase: false,
        auto_mask: false,
    };
    let recipe = |strokes| {
        let mut settings = edit(0., 0.);
        let mut mask = Mask::from_geometry(MaskGeometry::Brush { strokes });
        mask.adjustments.exposure = 2.;
        settings.masks.push(mask);
        settings
    };
    let render = |settings| {
        let id = worker.submit_fit(settings, false, Some(0));
        let preview = fit(&worker);
        assert_eq!(preview.id, id);
        let (index, coverage) = preview.mask_coverage.as_ref().unwrap();
        assert_eq!(*index, 0);
        assert_eq!(
            (coverage.width, coverage.height),
            (preview.width, preview.height)
        );
        assert!(coverage.width * coverage.height <= 2160 * 1440);
        preview
    };
    let off = render(recipe(vec![brush.clone()]));
    assert!(off.supports_native_detail && off.supports_reduced_detail);
    let auto = BrushStroke {
        auto_mask: true,
        ..brush.clone()
    };
    let settings = recipe(vec![auto.clone()]);
    let on = render(settings.clone());
    assert!(on.supports_native_detail && on.supports_reduced_detail);
    let pixel = |preview: &Preview, x: f32| {
        let c = &preview.mask_coverage.as_ref().unwrap().1;
        c.coverage[(c.height / 2) * c.width + (c.width as f32 * x) as usize]
    };
    assert!(pixel(&off, 0.35) > 0.95 && pixel(&off, 0.65) > 0.95);
    assert!(pixel(&on, 0.35) > 0.95 && pixel(&on, 0.65) < 0.05);
    let decoded = DevelopSettings::from_json(&settings.to_json().unwrap()).unwrap();
    let settled_id = worker.submit_final(decoded);
    let settled = fit(&worker);
    assert_eq!(settled.id, settled_id);
    assert_eq!(
        settled.rgba, on.rgba,
        "selected coverage and normal rendering share the same developed image"
    );
    let erase = render(recipe(vec![
        brush,
        BrushStroke {
            erase: true,
            ..auto
        },
    ]));
    assert!(pixel(&erase, 0.35) < 0.05 && pixel(&erase, 0.65) > 0.95);
    let restore = render(recipe(vec![]));
    assert!(restore.supports_native_detail && restore.supports_reduced_detail);
    assert_eq!(restore.rgba, base.rgba);
}

#[path = "support/proof.rs"]
mod proof;

#[test]
fn soft_proof_uses_screen_only_fit_tiles_masks_and_exports() {
    use rpe_core::develop::{Mask, MaskGeometry};
    use rpe_icc::{Intent, Profile, Transform};
    let directory = tempfile::tempdir().unwrap();
    let path = proof::write_photo(directory.path());
    let worker = RenderWorker::spawn(path.clone(), eframe::egui::Context::default());
    let base = fit(&worker);
    let mut settings = edit(0., 0.);
    let profile = Profile::from_bytes(&proof::narrow_profile()).unwrap();
    let transform = Transform::proof(&profile, None, Intent::RelativeColorimetric).unwrap();
    let convert = |src: &[f32], dst: &mut [f32]| {
        transform
            .apply(src, dst)
            .map_err(|e| rpe_core::CoreError::OutputColor(e.to_string()))
    };
    let raw = decode_editable(&path, 0).unwrap();
    let renderer = rpe_catalog::dcp::renderer_for(None, &raw, &path, &settings).unwrap();
    let export = || {
        let job = worker.start_export(settings.clone(), "proof.dng".into(), 87);
        let output = poll(|| job.poll()).unwrap();
        std::fs::read(output.path()).unwrap()
    };
    let ordinary_export = export();
    let id = worker.submit_fit_with_proof(settings.clone(), false, None, Some(transform.clone()));
    let simulated = fit(&worker);
    assert_eq!(simulated.id, id);
    assert_eq!(simulated.rgba, base.rgba);
    let transformed = simulated.screen_rgba.as_ref().unwrap();
    assert_ne!(transformed, &base.rgba);
    assert_eq!(
        transformed,
        &renderer
            .render_with_output(&raw, &settings, &RenderParams::full(), None, Some(&convert))
            .unwrap()
            .image
            .rgba
    );
    let keys = [
        DetailKey {
            window: (32, 16, 64, 48),
            scale: 1,
        },
        DetailKey {
            window: (64, 32, 128, 96),
            scale: 2,
        },
    ];
    worker.request_tiles(id, &keys);
    for key in keys {
        let tile = poll(|| worker.try_recv_detail());
        assert_eq!((tile.edit_id, tile.key), (id, key));
        let full = renderer
            .render_with_output(
                &raw,
                &settings,
                &RenderParams {
                    downsample: key.scale,
                    region: None,
                },
                None,
                Some(&convert),
            )
            .unwrap()
            .image;
        let (x, y, w, h) = key.window;
        let (x, y, w, h) = (x / key.scale, y / key.scale, w / key.scale, h / key.scale);
        let expected: Vec<_> = (y..y + h)
            .flat_map(|row| {
                let first = (row * full.width + x) * 4;
                full.rgba[first..first + w * 4].iter().copied()
            })
            .collect();
        assert_eq!(tile.rgba, expected);
    }
    assert_eq!(export(), ordinary_export);
    settings.masks.push(Mask::from_geometry(MaskGeometry::Rect {
        min: [0., 0.],
        max: [0.5, 1.],
        feather: 0.1,
    }));
    let mask_id =
        worker.submit_fit_with_proof(settings.clone(), false, Some(0), Some(transform.clone()));
    let mask_proof = fit(&worker);
    assert_eq!(mask_proof.id, mask_id);
    let id = worker.submit_fit(settings.clone(), false, Some(0));
    let normal = fit(&worker);
    assert_eq!(normal.id, id);
    assert_eq!(normal.rgba, mask_proof.rgba);
    assert_eq!(
        normal.mask_coverage.as_ref().unwrap().1.coverage,
        mask_proof.mask_coverage.as_ref().unwrap().1.coverage
    );
    assert!(normal.screen_rgba.is_none());
    assert_ne!(mask_proof.screen_rgba.as_ref().unwrap(), &normal.rgba);
    // A newer change cancels pending proof tiles and restores the sRGB image.
    let stale = worker.submit_fit_with_proof(settings.clone(), true, None, Some(transform));
    worker.request_tiles(stale, &keys);
    let clear = worker.submit_fit(settings, false, None);
    let restored = loop {
        let frame = fit(&worker);
        if frame.id == clear {
            break frame;
        }
    };
    assert!(restored.screen_rgba.is_none());
    assert!(worker.try_recv_detail().is_none());
    assert_eq!(restored.rgba, normal.rgba);
}
