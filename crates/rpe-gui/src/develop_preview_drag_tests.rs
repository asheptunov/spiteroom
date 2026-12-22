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
                caches(6400, true),
                Duration::ZERO,
            ),
        };
        let ctx = Context::default();
        let worker_ctx = ctx.clone();
        let (tx, requests) = mpsc::channel();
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
            self.submit(&pending, view);
            thread::sleep(self.interval);
        }
        self.settle(label, edit, view);
    }

    fn pixels(&self) -> &[u8] {
        &self.preview.native.patch.as_ref().unwrap().img.rgba
    }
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
