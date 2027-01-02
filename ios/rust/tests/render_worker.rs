use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rpe_core::{
    raw::decode_editable, render::viewport, CpuRenderer, DevelopSettings, RenderParams, Renderer,
};

#[path = "../src/render.rs"]
mod render;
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
