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
