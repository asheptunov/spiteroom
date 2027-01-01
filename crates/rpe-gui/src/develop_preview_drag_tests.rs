//! Exercise real request coalescing and texture creation without a native window.
use super::*;
use crate::develop_preview::denoise_tests::caches;
use std::time::{Duration, Instant};

struct Probe {
    ctx: Context,
    preview: LivePreview,
    path: PathBuf,
    interval: Duration,
}

impl Probe {
    fn start() -> (Self, thread::JoinHandle<()>) {
        let (path, cache, interval) = match std::env::var_os("RPE_PREVIEW_PROBE_RAW") {
            Some(path) => (
                PathBuf::from(path),
                Caches::default(),
                Duration::from_millis(40),
            ),
            None => (
                PathBuf::from("synthetic.arw"),
                Caches {
                    quick_from: Some(0),
                    ..caches(6400, true)
                },
                Duration::ZERO,
            ),
        };
        let ctx = Context::default();
        let worker_ctx = ctx.clone();
        let (tx, requests) = mpsc::sync_channel(REQUEST_DEPTH);
        let (responses, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            worker::worker_loop_cached(requests, responses, worker_ctx, cache)
        });
        let mut preview = LivePreview::default();
        preview.worker.replace(Worker { tx, rx });
        (
            Self {
                ctx,
                preview,
                path,
                interval,
            },
            handle,
        )
    }

    fn submit(&mut self, edit: &DevelopSettings, view: PreviewOptions<'_>) {
        self.preview.update(&self.ctx, 1, 1, &self.path, edit, view);
    }

    fn settle(&mut self, label: &str, edit: &DevelopSettings, view: PreviewOptions<'_>) {
        let start = Instant::now();
        self.submit(edit, view);
        let before = self.preview.shown_generation();
        let needs_base = self.preview.native.base.is_none();
        assert!(
            self.preview.is_rendering(),
            "no render requested for {label}"
        );
        let mut first = None;
        while self.preview.is_rendering() {
            assert!(
                start.elapsed() < Duration::from_secs(180),
                "{label} timed out"
            );
            thread::sleep(Duration::from_millis(2));
            self.preview.poll(&self.ctx);
            if before != self.preview.shown_generation() {
                first.get_or_insert(start.elapsed());
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(self.preview.error(), None);
        if needs_base {
            assert_ne!(
                self.preview.shown_generation(),
                before,
                "stale base for {label}"
            );
        }
        assert_eq!(&self.preview.requested.as_ref().unwrap().settings, edit);
        let patch = self.preview.native.patch.as_ref();
        assert_eq!(
            patch.map(|p| p.window),
            self.preview.requested.as_ref().unwrap().window
        );
        assert_eq!(patch.is_some(), view.visible.is_some());
        // Drain egui's upload queue like a frame consumer. This measures the CPU
        // handoff only. No graphics device or presentation loop is involved.
        let _ = self.ctx.tex_manager().write().take_delta();
        println!(
            "{label},first_ms={},settled_ms={}",
            first.unwrap_or(elapsed).as_millis(),
            elapsed.as_millis()
        );
    }

    fn drag(
        &mut self,
        label: &str,
        edit: &DevelopSettings,
        view: PreviewOptions<'_>,
        set: impl Fn(&mut DevelopSettings, f32),
    ) {
        let mut pending = edit.clone();
        for amount in [5., 22., 44., 78., 95.] {
            set(&mut pending, amount);
            self.submit(
                &pending,
                PreviewOptions {
                    dragging: true,
                    ..view
                },
            );
            thread::sleep(self.interval);
        }
        self.settle(label, edit, view);
    }

    fn pixels(&self) -> &[u8] {
        &self.preview.native.patch.as_ref().unwrap().img.rgba
    }
}

/// Opt in with RPE_PREVIEW_PROBE_RAW on an idle machine. Report actual
/// accepted textures and the longest gap between them at 60 input steps.
/// Keep the timing out of test assertions because CI shares its CPU.
#[test]
fn exposure_drag_cadence_at_fit() {
    if std::env::var_os("RPE_PREVIEW_PROBE_RAW").is_none() {
        return;
    }
    let (mut probe, worker) = Probe::start();
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    let fit = PreviewOptions {
        downsample: Some(4),
        ..Default::default()
    };
    let gpu = super::super::gpu::tests::probe(&probe.ctx);
    probe.settle("exposure_load", &edit, fit);
    if let Some(ref device) = gpu {
        device.wait_for_ready();
    }
    let interval = std::env::var("RPE_PREVIEW_INTERVAL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(16);
    let start = Instant::now();
    let mut last = Duration::ZERO;
    let mut gap = Duration::ZERO;
    let mut shown = 0;
    for i in 1..=60 {
        edit.exposure = i as f32 * 0.025;
        let before = probe.preview.shown_generation();
        probe.submit(
            &edit,
            PreviewOptions {
                dragging: true,
                ..fit
            },
        );
        if probe.preview.shown_generation() != before {
            shown += 1;
            let now = start.elapsed();
            gap = gap.max(now - last);
            last = now;
        }
        let _ = probe.ctx.tex_manager().write().take_delta();
        thread::sleep(Duration::from_millis(i * interval).saturating_sub(start.elapsed()));
    }
    let elapsed = start.elapsed();
    gap = gap.max(elapsed - last);
    println!(
        "exposure_drag,shown={shown},max_gap_ms={},duration_ms={}",
        gap.as_millis(),
        elapsed.as_millis()
    );
    edit.exposure = 0.35;
    probe.settle("exposure_release", &edit, fit);
    if let Some(device) = gpu {
        device.check_draws();
    }
    assert_eq!(probe.preview.shown_downsample, fit.downsample);
    drop(probe);
    worker.join().unwrap();
}

#[test]
fn slider_drag_settles_on_latest_edit_at_fit_and_native_zoom() {
    let (mut probe, worker) = Probe::start();
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.edge_demosaic = true;
    edit.color_nr = 60.;
    edit.luma_nr = 35.;
    let fit = PreviewOptions {
        downsample: Some(4),
        ..Default::default()
    };
    probe.settle("load", &edit, fit);
    let fit_reference = probe.preview.shown_rgba.clone();
    let full = probe.preview.full_size_for(1, 1, &probe.path).unwrap();
    let (w, h) = (full.x as usize, full.y as usize);
    let width = 1920.min(w / 2);
    let height = 1080.min(h);
    let native = PreviewOptions {
        visible: Some((((w - width) / 2, (h - height) / 2, width, height), full)),
        downsample: Some(1),
        ..Default::default()
    };
    let luma = |s: &mut DevelopSettings, value| s.luma_nr = value;
    let color = |s: &mut DevelopSettings, value| s.color_nr = value;
    probe.drag("fit_luma", &edit, fit, luma);
    assert!(probe.preview.shown_rgba == fit_reference);
    probe.drag("fit_color", &edit, fit, color);
    assert!(probe.preview.shown_rgba == fit_reference);
    probe.settle("zoom", &edit, native);
    let reference = probe.pixels().to_vec();
    probe.drag("zoom_luma", &edit, native, luma);
    assert!(probe.pixels() == reference);
    assert!(probe.preview.shown_downsample.unwrap() >= w.max(h).div_ceil(PROXY_MAX_DIM));
    probe.drag("zoom_color", &edit, native, color);
    assert!(probe.pixels() == reference);
    probe.settle("return_fit", &edit, fit);
    assert!(probe.preview.shown_rgba == fit_reference);
    if std::env::var_os("RPE_PREVIEW_PROBE_RAW").is_none() {
        use rpe_core::Renderer;
        let mut changed = edit.clone();
        changed.exposure = 0.35;
        probe.drag("fit_exposure", &changed, fit, |s, v| s.exposure = v / 50.);
        let raw = caches(6400, true).decoded.unwrap().2;
        let expected = CpuRenderer::default()
            .render(
                &raw,
                &changed,
                &RenderParams {
                    downsample: 4,
                    region: None,
                },
            )
            .unwrap()
            .image;
        assert!(probe.preview.shown_rgba.as_ref().unwrap().2 == expected.rgba);
        assert!(probe.preview.shown_rgba != fit_reference);
    }
    drop(probe);
    worker.join().unwrap();
}

#[test]
fn native_base_requires_matching_asset_scale_and_reconstruction() {
    let mut cached = caches(3200, true);
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.edge_demosaic = true;
    let mut req = crate::develop_preview::denoise_tests::request(settings);
    let raw = &cached.decoded.as_ref().unwrap().2;
    let head = CpuRenderer::default()
        .working_image_for_settings(
            raw,
            &RenderParams {
                downsample: 2,
                ..Default::default()
            },
            &req.settings,
            None,
        )
        .unwrap();
    cached.heads.push((1, 2, head));
    assert_eq!(base_scale(&cached, &req, 4), 2);
    req.id = 2;
    assert_eq!(base_scale(&cached, &req, 4), 4);
    req.id = 1;
    req.settings.edge_demosaic = false;
    assert_eq!(base_scale(&cached, &req, 4), 4);
    req.settings.edge_demosaic = true;
    cached.heads[0].1 = 1;
    assert_eq!(base_scale(&cached, &req, 4), 4);
    cached.heads[0].1 = 2;
    cached.heads[0].2.width = 4096;
    cached.heads[0].2.height = 2160;
    assert_eq!(base_scale(&cached, &req, 4), 4);
}

#[test]
fn oversized_half_preview_reduces_before_eviction_and_stays_native_only() {
    use rpe_core::Renderer;

    let mut c = caches(1603, true);
    let mut req = crate::develop_preview::denoise_tests::request(DevelopSettings::default());
    req.settings.upgrade_process();
    req.settings.set_edge_demosaic(true);
    req.settings.luma_nr = 35.;
    req.settings.color_nr = 60.;
    let cpu = CpuRenderer::default();
    let raw = Arc::clone(&c.decoded.as_ref().unwrap().2);
    let half = render_pass(&cpu, &mut c, &req, 2).unwrap().unwrap().0;
    assert_eq!(half.width, 801);
    // Three is the proxy scale for this strip. Force the same eviction
    // decision as a >4 MP head without allocating a large sensor per test.
    let proxy = RenderParams::for_max_dim(&raw, PROXY_MAX_DIM).downsample;
    assert_eq!(proxy, 3);
    req.window = Some((321, 0, 256, 32));
    req.cancel.store(true, Ordering::Relaxed);
    c.retain_native(&req, proxy, proxy);
    assert_eq!(c.heads.len(), 1);
    assert!(c.native.background.is_none());
    req.cancel.store(false, Ordering::Relaxed);
    for color in [60., 80.] {
        req.settings.color_nr = color;
        let t = target(&req, &raw, 1, proxy).unwrap();
        c.retain_native(&req, proxy, proxy);
        assert!(c.heads.is_empty());
        // Regrouping 2×2 half-size blocks gives scale 4, never scale 3.
        let (base, hist, ds, _, _) = base_pass(&cpu, &mut c, &req, proxy).unwrap().unwrap();
        assert_eq!((ds, base.width), (4, 400));
        assert_eq!(hist, base.histogram(HISTOGRAM_BINS));
        let frame = c.native.render(&cpu, &raw, &req, t).unwrap().unwrap();
        let Frame::Patch(image, (321, 0, 256, 32), None, None) = frame else {
            panic!("expected a native patch")
        };
        let full = cpu
            .render(&raw, &req.settings, &RenderParams::full())
            .unwrap()
            .image;
        for row in 0..32 {
            let start = 4 * (row * full.width + 321);
            assert!(image.rgba[row * 1024..][..1024] == full.rgba[start..][..1024]);
        }
    }
    req.mask_overlay = Some(0);
    c.retain_native(&req, proxy, proxy);
    assert!(c.native.background.is_none());
    req.mask_overlay = None;
    req.settings.color_nr = 60.;
    req.window = None;
    assert_eq!(render_pass(&cpu, &mut c, &req, 2).unwrap().unwrap().0, half);
    req.window = Some((321, 0, 256, 32));
    req.settings.set_edge_demosaic(false);
    c.retain_native(&req, proxy, proxy);
    assert!(c.native.background.is_none());
}

#[test]
fn switching_zoom_during_manual_nr_rejects_late_frames_in_both_shells() {
    use rpe_core::Renderer;

    for (gallery, pattern) in [(false, "RGGB"), (true, rpe_core::test_support::XTRANS)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.dng");
        std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
        let (mut app, id) = crate::smoke_helpers::app_with_asset_path(&path);
        let settings = app.develop.working_mut();
        settings.upgrade_process();
        settings.set_edge_demosaic(true);

        // Keep a real decoded mosaic in the worker cache. Only the existence
        // and identity of the catalog file matter for this preview.
        let mut cache = caches(3200, true);
        let stamp = std::fs::metadata(&path).unwrap();
        cache.source_stamp = Some((stamp.len(), stamp.modified().ok()));
        let source = cache.decoded.as_mut().unwrap();
        source.0 = id;
        source.1 = path;
        let metadata = &mut Arc::get_mut(&mut source.2).unwrap().metadata;
        metadata.cfa_pattern = pattern.into();
        metadata.black_levels = vec![512.; pattern.len()];
        let raw = Arc::clone(&source.2);
        let fresh = |edit: &DevelopSettings, downsample| {
            let params = RenderParams {
                downsample,
                region: None,
            };
            CpuRenderer::default()
                .render(&raw, edit, &params)
                .unwrap()
                .image
        };

        // Relay real responses by hand. A completed pass can be delivered
        // after the zoom changes without racing a timer or the worker.
        let (preview, requests, deliver) = crate::develop_preview::tests::headless();
        *app.preview_state.preview_mut() = preview;
        let (commands, rx) = mpsc::channel();
        let (tx, results) = mpsc::channel();
        let worker =
            thread::spawn(move || worker::worker_loop_cached(rx, tx, Context::default(), cache));
        let submit = || {
            let req = requests.try_recv().unwrap();
            assert!(requests.try_recv().is_err());
            commands.send(req.clone()).unwrap();
            req
        };
        let receive = |req: &Request, finished| {
            let response = results.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!(response.generation, req.generation);
            assert_eq!(response.finished, finished);
            assert!(
                response.result.is_ok(),
                "{:?}",
                response.result.as_ref().err()
            );
            response
        };
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut crate::RpeApp| {
                app.photo_surface(ui, &ui.ctx().clone(), id, gallery);
            },
            app,
        );
        crate::v2::enable(&h.ctx, gallery);
        h.set_size(egui::vec2(800., 600.));
        h.step();
        let first = submit();
        deliver.send(receive(&first, false)).unwrap();
        deliver.send(receive(&first, true)).unwrap();
        h.step();

        // At 50% the coarse proxy is transient. A switch to 1:1 must not
        // reuse it, even when the worker has already finished the fine pass.
        let zoom = h.state_mut().preview_state.zoom_mut();
        zoom.toggle(None);
        zoom.zoom_by(0.5, None);
        assert!(h
            .state_mut()
            .develop
            .working_mut()
            .set_slider("luma_nr", 53.));
        h.step();
        let coarse = submit();
        assert_eq!(coarse.downsample, Some(2));
        deliver.send(receive(&coarse, false)).unwrap();
        let late_whole = receive(&coarse, true);
        h.step();
        let shown = h.state().preview_state.preview().shown_generation();
        h.state_mut().preview_state.zoom_mut().zoom_by(2., None);
        h.step();
        let native = submit();
        assert!(coarse.cancel.load(Ordering::Relaxed));
        assert_eq!(native.reuse_base, None);
        let (x, y, w, height) = native.window.unwrap();
        deliver.send(late_whole).unwrap();
        h.step();
        let preview = h.state().preview_state.preview();
        assert_eq!(preview.shown_generation(), shown);
        assert!(preview.is_rendering());
        deliver.send(receive(&native, false)).unwrap();
        deliver.send(receive(&native, true)).unwrap();
        h.step();
        let preview = h.state().preview_state.preview();
        assert!(!preview.is_rendering());
        let patch = preview.native.patch.as_ref().unwrap();
        assert_eq!(patch.window, (x, y, w, height));
        let full = fresh(h.state().develop.working(), 1);
        for row in 0..height {
            let start = 4 * ((row + y) * full.width + x);
            assert!(patch.img.rgba[4 * row * w..][..4 * w] == full.rgba[start..][..4 * w]);
        }

        // Start a new Color edit at native zoom. Its background is allowed
        // to use a reduced cached head, but the settled Fit must be exact.
        assert!(h
            .state_mut()
            .develop
            .working_mut()
            .set_slider("color_nr", 82.));
        h.step();
        let color = submit();
        deliver.send(receive(&color, false)).unwrap();
        let late_patch = receive(&color, true);
        assert!(matches!(&late_patch.result, Ok(Frame::Patch(..))));
        h.step();
        h.state_mut().preview_state.zoom_mut().toggle(None);
        h.step();
        let fit = submit();
        assert!(color.cancel.load(Ordering::Relaxed));
        assert_eq!(fit.window, None);
        let ds = fit.downsample.unwrap();
        assert!(ds > 2);
        deliver.send(late_patch).unwrap();
        h.step();
        let preview = h.state().preview_state.preview();
        assert!(preview.is_rendering());
        assert!(preview.native.patch.is_none());
        if ds < raw.width.div_ceil(PROXY_MAX_DIM) {
            deliver.send(receive(&fit, false)).unwrap();
        }
        deliver.send(receive(&fit, true)).unwrap();
        h.step();
        let preview = h.state().preview_state.preview();
        assert!(!preview.is_rendering());
        assert_eq!(preview.shown_downsample, Some(ds));
        let expected = fresh(h.state().develop.working(), ds);
        assert!(preview.shown_rgba.as_ref().unwrap().2 == expected.rgba);
        drop(commands);
        worker.join().unwrap();
    }
}

#[test]
fn navigation_syncs_the_selected_recipe_before_render_in_both_shells() {
    use egui_kittest::kittest::Queryable;

    for gallery in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let catalog = rpe_catalog::Catalog::open_in_memory().unwrap();
        let dng = rpe_core::test_support::mosaic_dng(32, 32, &[2048; 1024]);
        let [first, next] = [0, 1].map(|n| {
            let mut photo = crate::smoke_helpers::fake_asset_n(n);
            photo.path = dir.path().join(format!("{n}.dng"));
            std::fs::write(&photo.path, &dng).unwrap();
            photo.develop.exposure = n as f32 + 1.;
            catalog.insert_asset(&photo).unwrap()
        });
        let mut app = crate::RpeApp::new(catalog);
        app.session.set_active(first);
        app.sync_working();
        rpe_core::develop::set_ai_denoise(app.develop.working_mut(), true);
        let version = app.session.catalog.active_develop_version(next).unwrap().id;
        let (preview, requests, deliver) = crate::develop_preview::tests::headless();
        *app.preview_state.preview_mut() = preview;
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut crate::RpeApp| {
                let selected = app.session.active_id().unwrap();
                app.photo_surface(ui, &ui.ctx().clone(), selected, gallery);
            },
            app,
        );
        crate::v2::enable(&h.ctx, gallery);
        h.step();
        let pending = requests.try_recv().expect("first photo requested");

        // Change selection after sync, while the first photo is still pending.
        h.state_mut().session.set_active(next);
        h.step();
        let current = requests
            .try_recv()
            .expect("next photo requested this frame");
        assert_eq!((current.id, current.version), (next, version));
        assert_eq!(current.settings.exposure, 2.);
        assert!(!current.settings.ai_denoise.enabled);
        assert!(current.ticket.is_none());
        h.get_by_label("Rendering…");

        let reply = |generation, pixel| {
            let img = RenderedImage {
                width: 1,
                height: 1,
                rgba: vec![pixel, 0, 0, 255],
            };
            let hist = img.histogram(HISTOGRAM_BINS);
            deliver
                .send(Response {
                    generation,
                    result: Ok(Frame::Whole((img, hist, 1, None, None), (1, 1))),
                    render_ms: 1.,
                    finished: true,
                    status_only: false,
                    short_white: None,
                    denoise: DenoiseStatus::Off,
                })
                .unwrap();
        };
        reply(pending.generation, 100);
        h.step();
        h.get_by_label("Rendering…");
        reply(current.generation, 200);
        h.step();
        assert!(h.query_by_label("Rendering…").is_none());
        assert!(h
            .state()
            .preview_state
            .preview()
            .texture_for(next, version, &current.path)
            .is_some());
    }
}

#[test]
fn opening_at_native_zoom_shows_the_same_window_as_zooming_in() {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    assert!(edit.uses_edge_demosaic());
    let window = |full: egui::Vec2| PreviewOptions {
        visible: Some(((1600, 0, 1920, full.y as usize), full)),
        downsample: Some(1),
        ..Default::default()
    };
    let fit = PreviewOptions {
        downsample: Some(4),
        ..Default::default()
    };
    let (mut probe, worker) = Probe::start();
    probe.settle("fit", &edit, fit);
    let full = probe.preview.full_size_for(1, 1, &probe.path).unwrap();
    let fitted = probe.preview.shown_rgba.clone();
    probe.settle("zoom", &edit, window(full));
    let zoomed = probe.pixels().to_vec();
    drop(probe);
    worker.join().unwrap();

    let (mut probe, worker) = Probe::start();
    // The first picture tells the view how large the photo is.
    probe.submit(&edit, window(full));
    while probe.preview.native.geometry.is_none() {
        thread::sleep(Duration::from_millis(2));
        probe.preview.poll(&probe.ctx);
        assert_eq!(probe.preview.error(), None);
    }
    probe.settle("open", &edit, window(full));
    assert!(probe.pixels() == zoomed);
    probe.settle("fit", &edit, fit);
    assert!(probe.preview.shown_rgba == fitted);
    drop(probe);
    worker.join().unwrap();
}
