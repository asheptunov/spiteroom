use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant};

use eframe::egui;
use rpe_core::{
    raw::decode_editable,
    render::{
        bounded_preview::{BoundedPreview, PreviewHead},
        viewport,
    },
    CpuRenderer, DecodedRaw, DevelopSettings,
};

use crate::render_denoise as denoise;
#[path = "render_detail.rs"]
mod detail;
pub use detail::{Detail, DetailKey, DETAIL_TILE_SIDE};
#[path = "render_subject.rs"]
mod selection;
pub use selection::enabled_benchmark as subject_benchmark_enabled;
pub use selection::SelectionResult;
use spiteroom_ios_bridge::subject::Target;
#[path = "render_export.rs"]
pub(crate) mod export;
#[cfg(target_os = "ios")]
pub(crate) use export::recover_exports;
use export::ExportJob;
pub use export::{ExportTask, Output as ExportOutput};

const MAX_PREVIEW_DIM: usize = 2_160;
const MAX_PREVIEW_PIXELS: usize = 2_160 * 1_440;
const SETTLE_DELAY: Duration = Duration::from_millis(120);

pub struct Preview {
    pub id: u64,
    pub exposure: f32,
    pub contrast: f32,
    pub as_shot: (f32, f32),
    pub fine_detail_supported: bool,
    pub width: usize,
    pub height: usize,
    pub full_width: usize,
    pub full_height: usize,
    pub oriented_size: (usize, usize),
    pub crop: Option<rpe_core::Crop>,
    pub orientation: Option<rpe_core::Orientation>,
    pub interactive: bool,
    pub supports_native_detail: bool,
    pub supports_reduced_detail: bool,
    pub rgba: Vec<u8>,
    /// Optional proof plane for display; rgba is the ordinary sRGB scope input.
    pub screen_rgba: Option<Vec<u8>>,
    pub mask_coverage: Option<(usize, rpe_core::render::RenderedMaskCoverage)>,
    pub timing: Timing,
}

pub struct Timing {
    /// Time from worker startup request to the first CPU preview.
    pub cold_ms: Option<f64>,
    /// Time from slider submission to CPU preview, including queue time.
    pub slider_ms: Option<f64>,
    /// Process-lifetime peak physical footprint reported by the Apple kernel.
    pub peak_mib: Option<f64>,
    /// Input timestamp for measuring subsequent texture upload and frame presentation.
    pub issued_at: Instant,
}

struct FitRequest {
    mask: Option<usize>,
    id: u64,
    settings: DevelopSettings,
    proof: Option<rpe_icc::Transform>,
    issued_at: Instant,
    interactive: bool,
    cancel: Arc<AtomicBool>,
}

enum Work {
    Fit(FitRequest),
    Detail(detail::Request),
    Selection(selection::SelectionRequest),
    Export(ExportJob),
}

#[derive(Default)]
struct Queue {
    newest_id: u64,
    settled_id: Option<u64>,
    fit_cancel: Option<Arc<AtomicBool>>,
    pending: Option<FitRequest>,
    first: Option<Preview>,
    complete: Option<Result<Preview, String>>,
    detail: detail::Queue,
    selection: selection::SelectionQueue,
    closed: bool,
    export: Option<ExportJob>,
    export_cancel: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
struct Mailbox {
    queue: Mutex<Queue>,
    ready: Condvar,
    lifecycle: Option<spiteroom_ios_bridge::Request>,
    stop: Arc<AtomicBool>,
}

impl Mailbox {
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
            || self
                .lifecycle
                .as_ref()
                .is_some_and(|request| request.cancelled())
    }

    fn bind_cancellation(&self, flag: &Arc<AtomicBool>) {
        if let Some(request) = &self.lifecycle {
            request.bind_cancellation(flag);
        }
    }

    fn next(&self, refine: &mut Option<FitRequest>) -> Option<Work> {
        let mut queue = self.queue.lock().unwrap();
        loop {
            if queue.closed || self.cancelled() {
                return None;
            }
            if let Some(job) = queue.export.take() {
                return Some(Work::Export(job));
            }
            if let Some(request) = queue.pending.take() {
                *refine = None;
                return Some(Work::Fit(request));
            }
            if let Some(request) = queue.selection.take() {
                return Some(Work::Selection(request));
            }
            if let Some(request) = refine {
                let deadline = request.issued_at + SETTLE_DELAY;
                if let Some(wait) = deadline.checked_duration_since(Instant::now()) {
                    queue = self.ready.wait_timeout(queue, wait).unwrap().0;
                    continue;
                }
                return refine.take().map(Work::Fit);
            }
            let settled_id = queue.settled_id;
            if let Some(request) = queue.detail.take_ready(settled_id) {
                return Some(Work::Detail(request));
            }
            queue = self
                .ready
                .wait_timeout(queue, Duration::from_millis(100))
                .unwrap()
                .0;
        }
    }

    fn publish_fit(&self, preview: Preview, repaint: &egui::Context) {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed
            || self.cancelled()
            || (!preview.interactive && preview.id != 0 && preview.id != queue.newest_id)
        {
            return;
        }
        if !preview.interactive && preview.id == queue.newest_id {
            queue.settled_id = Some(preview.id);
        }
        // Keep the cold result; later scrub frames can replace one another.
        if preview.id == 0 {
            queue.first = Some(preview);
        } else {
            queue.complete = Some(Ok(preview));
        }
        drop(queue);
        repaint.request_repaint();
    }
}

pub fn bounded_fit_enabled() -> bool {
    std::env::args_os().any(|argument| argument == "--bounded-fit")
}

pub struct RenderWorker {
    mailbox: Arc<Mailbox>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RenderWorker {
    #[cfg(test)]
    pub fn spawn(path: PathBuf, repaint: egui::Context) -> Self {
        Self::spawn_inner(
            move || Ok((path, ())),
            repaint,
            None,
            initial_settings(),
            None,
            0,
            None,
        )
    }

    #[cfg(test)]
    pub fn spawn_scoped(
        path: PathBuf,
        repaint: egui::Context,
        request: spiteroom_ios_bridge::Request,
    ) -> Self {
        Self::spawn_scoped_with_settings(path, repaint, request, initial_settings())
    }

    #[cfg(test)]
    pub fn spawn_scoped_with_settings(
        path: PathBuf,
        repaint: egui::Context,
        request: spiteroom_ios_bridge::Request,
        settings: DevelopSettings,
    ) -> Self {
        Self::spawn_scoped_with_proof(path, repaint, request, settings, None)
    }

    pub fn spawn_scoped_with_proof(
        path: PathBuf,
        repaint: egui::Context,
        request: spiteroom_ios_bridge::Request,
        settings: DevelopSettings,
        proof: Option<rpe_icc::Transform>,
    ) -> Self {
        Self::spawn_inner(
            move || Ok((path, ())),
            repaint,
            Some(request),
            settings,
            proof,
            0,
            None,
        )
    }

    #[cfg(target_os = "ios")]
    pub fn spawn_file(
        source: crate::catalog_session::CatalogPhoto,
        repaint: egui::Context,
        request: spiteroom_ios_bridge::Request,
        settings: DevelopSettings,
        proof: Option<rpe_icc::Transform>,
    ) -> Self {
        let access = request.clone();
        let frame = source.asset.frame_index as usize;
        let catalog = Some(source.catalog_path().to_owned());
        Self::spawn_inner(
            move || {
                let lease = source.resolve(spiteroom_ios_bridge::native::NativeProvider, access)?;
                Ok((lease.path().to_path_buf(), lease))
            },
            repaint,
            Some(request),
            settings,
            proof,
            frame,
            catalog,
        )
    }

    fn spawn_inner<L: Send + 'static>(
        open: impl FnOnce() -> Result<(PathBuf, L), String> + Send + 'static,
        repaint: egui::Context,
        lifecycle: Option<spiteroom_ios_bridge::Request>,
        settings: DevelopSettings,
        proof: Option<rpe_icc::Transform>,
        frame: usize,
        catalog: Option<PathBuf>,
    ) -> Self {
        let started = Instant::now();
        let mailbox = Arc::new(Mailbox {
            lifecycle,
            ..Default::default()
        });
        let worker = Arc::clone(&mailbox);
        let thread = match std::thread::Builder::new()
            .name("raw-preview".into())
            .spawn(move || {
                let result = open().and_then(|(path, lease)| {
                    let result = run_worker(
                        path,
                        started,
                        &worker,
                        &repaint,
                        (settings, proof),
                        frame,
                        catalog,
                    );
                    drop(lease);
                    result
                });
                if let Err(error) = result {
                    if !worker.cancelled() {
                        worker.queue.lock().unwrap().complete = Some(Err(error));
                    }
                    repaint.request_repaint();
                }
            }) {
            Ok(thread) => Some(thread),
            Err(error) => {
                mailbox.queue.lock().unwrap().complete = Some(Err(error.to_string()));
                None
            }
        };
        Self { mailbox, thread }
    }

    /// Signal the worker without waiting on the UI thread. Its owner can keep
    /// the handle until RAW decode exits before starting the next photo.
    pub fn shutdown(&self) {
        self.mailbox.stop.store(true, Ordering::Relaxed);
        let mut queue = self.mailbox.queue.lock().unwrap();
        queue.closed = true;
        if let Some(cancel) = &queue.fit_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        queue.first = None;
        queue.complete = None;
        queue.detail.clear();
        queue.selection.clear();
        queue.export = None;
        if let Some(cancel) = queue.export_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.mailbox.ready.notify_one();
    }

    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    #[cfg(test)]
    pub fn submit(&self, settings: DevelopSettings) -> u64 {
        self.submit_fit(settings, true, None)
    }

    #[cfg(test)]
    pub fn submit_final(&self, settings: DevelopSettings) -> u64 {
        self.submit_fit(settings, false, None)
    }

    #[cfg(test)]
    pub fn submit_fit(
        &self,
        settings: DevelopSettings,
        interactive: bool,
        mask: Option<usize>,
    ) -> u64 {
        self.submit_fit_with_proof(settings, interactive, mask, None)
    }

    pub fn submit_fit_with_proof(
        &self,
        settings: DevelopSettings,
        interactive: bool,
        mask: Option<usize>,
        proof: Option<rpe_icc::Transform>,
    ) -> u64 {
        let issued_at = Instant::now();
        let mut queue = self.mailbox.queue.lock().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        self.mailbox.bind_cancellation(&cancel);
        if let Some(previous) = queue.fit_cancel.replace(Arc::clone(&cancel)) {
            previous.store(true, Ordering::Relaxed);
        }
        queue.detail.clear();
        queue.settled_id = None;
        queue.newest_id += 1;
        let id = queue.newest_id;
        queue.pending = Some(FitRequest {
            mask,
            id,
            settings,
            proof,
            issued_at,
            interactive,
            cancel,
        });
        self.mailbox.ready.notify_one();
        id
    }

    pub fn start_export(&self, settings: DevelopSettings, name: String, quality: u8) -> ExportTask {
        let cancel = Arc::new(AtomicBool::new(false));
        self.mailbox.bind_cancellation(&cancel);
        let progress = Arc::new(Mutex::new(0.0));
        let (sender, result) = std::sync::mpsc::channel();
        let mut queue = self.mailbox.queue.lock().unwrap();
        queue.detail.clear();
        queue.selection.clear();
        if let Some(previous) = queue.export_cancel.replace(cancel.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        if !queue.closed {
            queue.export = Some(ExportJob {
                settings,
                name,
                quality,
                cancel: cancel.clone(),
                progress: progress.clone(),
                result: sender,
            });
        }
        self.mailbox.ready.notify_one();
        ExportTask {
            cancel,
            progress,
            result,
        }
    }

    pub fn try_recv(&self) -> Option<Result<Preview, String>> {
        let mut queue = self.mailbox.queue.lock().unwrap();
        if self.mailbox.cancelled() {
            return None;
        }
        queue.first.take().map(Ok).or_else(|| queue.complete.take())
    }

    pub fn request_tiles(&self, edit_id: u64, keys: &[DetailKey]) -> u64 {
        let mut queue = self.mailbox.queue.lock().unwrap();
        if edit_id != queue.newest_id {
            return 0;
        }
        let id = queue.detail.request(edit_id, keys);
        self.mailbox.ready.notify_one();
        id
    }

    /// The settings are captured by the caller at the selection click.
    /// A newer request supersedes any in-flight selection for this photo.
    pub fn request_selection(&self, settings: DevelopSettings, target: Target) -> u64 {
        let cancel = Arc::new(AtomicBool::new(false));
        self.mailbox.bind_cancellation(&cancel);
        let mut queue = self.mailbox.queue.lock().unwrap();
        let id = queue.selection.submit(settings, target, cancel);
        self.mailbox.ready.notify_one();
        id
    }

    pub fn try_recv_selection(&self) -> Option<SelectionResult> {
        if self.mailbox.cancelled() {
            return None;
        }
        self.mailbox.queue.lock().unwrap().selection.poll()
    }

    pub fn cancel_selection(&self) {
        self.mailbox.queue.lock().unwrap().selection.clear();
    }

    pub fn clear_detail(&self) {
        self.mailbox.queue.lock().unwrap().detail.clear();
    }

    pub fn try_recv_detail(&self) -> Option<Detail> {
        if self.mailbox.cancelled() {
            return None;
        }
        let tile = self.mailbox.queue.lock().unwrap().detail.pop();
        if tile.is_some() {
            self.mailbox.ready.notify_one();
        }
        tile
    }
}

impl Drop for RenderWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[test]
fn ai_export_is_queued_for_attachment_validation() {
    let worker = RenderWorker {
        mailbox: Arc::default(),
        thread: None,
    };
    let mut settings = initial_settings();
    settings.ai_denoise.enabled = true;
    settings.ai_denoise.amount = 100.;
    let job = worker.start_export(settings, "photo.raw".into(), 100);
    assert!(job.poll().is_none());
    assert!(worker.mailbox.queue.lock().unwrap().export.is_some());
}

#[test]
fn transferred_ai_worker_cold_fit_native_and_export() {
    use rpe_catalog::denoise_attachment as attachment;
    use rpe_core::{render::camera_dimensions, AiPlate, RenderParams};
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("generated.dng");
    let catalog = dir.path().join("Library.rpedb");
    let (w, h) = (2162, 64);
    let samples: Vec<_> = (0..w * h).map(|i| (1000 + i % 16000) as u16).collect();
    std::fs::write(
        &original,
        rpe_core::test_support::mosaic_dng(w, h, &samples),
    )
    .unwrap();
    let raw = decode_editable(&original, 0).unwrap();
    let mut settings = initial_settings();
    rpe_core::develop::set_ai_denoise(&mut settings, true);
    settings.color_nr = 30.;
    settings.luma_nr = 40.;
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let identity = attachment::Identity::for_settings(&hash, 0, &raw, &settings);
    let path = attachment::path(&catalog, identity).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (w, h) = camera_dimensions(&raw);
    let plate = AiPlate::new(
        w,
        h,
        (0..w * h)
            .map(|i| [4000 + (i % 1000) as u16, 5000, 6000])
            .collect(),
    )
    .unwrap();
    attachment::write(&mut std::fs::File::create(path).unwrap(), identity, &plate).unwrap();
    let recipe = settings.clone();
    let worker = RenderWorker::spawn_inner(
        move || Ok((original, ())),
        egui::Context::default(),
        None,
        settings,
        None,
        0,
        Some(catalog),
    );
    fn wait<T>(mut poll: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(result) = poll() {
                return result;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(30));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    let fit = wait(|| worker.try_recv()).unwrap();
    assert!(fit.supports_native_detail);
    assert!(fit.width < fit.full_width);
    let full = CpuRenderer::default()
        .render_with_ai_plate(&raw, &recipe, &RenderParams::full(), Some(plate))
        .unwrap()
        .image;
    let key = DetailKey {
        window: (512, 0, 256, h),
        scale: 1,
    };
    let request = worker.request_tiles(fit.id, &[key]);
    let tile = wait(|| worker.try_recv_detail());
    assert_eq!(tile.id, request);
    assert!(tile.has_pixels());
    for y in 0..h {
        assert_eq!(
            &tile.rgba[y * 256 * 4..(y + 1) * 256 * 4],
            &full.rgba[(y * w + 512) * 4..(y * w + 768) * 4]
        );
    }
    let task = worker.start_export(recipe, "generated.dng".into(), 90);
    let output = wait(|| task.poll()).unwrap();
    assert_eq!(
        image::image_dimensions(output.path()).unwrap(),
        (w as u32, h as u32)
    );
}

#[cfg(test)]
fn initial_settings() -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings
}

fn run_worker(
    path: PathBuf,
    started: Instant,
    mailbox: &Mailbox,
    repaint: &egui::Context,
    (mut settings, mut proof): (DevelopSettings, Option<rpe_icc::Transform>),
    frame: usize,
    catalog: Option<PathBuf>,
) -> Result<(), String> {
    if mailbox.cancelled() {
        return Ok(());
    }
    let benchmark = std::env::args_os().any(|arg| arg == "--bench-interactive");
    let source = denoise::Source::new(&path, catalog.as_deref(), frame as u32);
    let raw = Arc::new(decode_editable(&path, frame).map_err(|error| error.to_string())?);
    if mailbox.cancelled() {
        return Ok(());
    }
    if benchmark {
        log_footprint("decoded");
    }
    let mut renderer = rpe_catalog::dcp::renderer_for(catalog.as_deref(), &raw, &path, &settings)
        .map_err(|error| error.to_string())?;
    if bounded_fit_enabled() {
        // Compare direct sensor block averaging without Detail sharpening.
        settings.set_edge_demosaic(false);
        settings.sharpen.amount = 0.0;
    }
    let cold_cancel = Arc::clone(&mailbox.stop);
    mailbox.bind_cancellation(&cold_cancel);
    let mut fit = BoundedPreview::new(MAX_PREVIEW_DIM, MAX_PREVIEW_PIXELS)
        .map_err(|error| error.to_string())?;
    let mut head = denoise::prepare(&source, &mut fit, &renderer, &raw, &settings, &cold_cancel)?;
    if benchmark {
        log_footprint("fit_head");
    }
    let mut full_size = viewport::full_size(&raw, &settings);
    let cold = FitRequest {
        mask: None,
        id: 0,
        settings: settings.clone(),
        proof: proof.clone(),
        issued_at: started,
        interactive: false,
        cancel: cold_cancel.clone(),
    };
    let first = render_fit(
        &mut fit,
        &renderer,
        &head,
        &raw,
        &settings,
        full_size,
        &cold,
        &cold_cancel,
    )?
    .ok_or("Could not develop the sensor preview")?;
    if benchmark {
        log_footprint("fit_rendered");
    }
    mailbox.publish_fit(first, repaint);

    if mailbox.cancelled() {
        return Ok(());
    }
    let mut reduced = fit.reduced(&renderer, &head, &raw, &settings, Some(&cold_cancel));
    let mut native = viewport::NativeHeadCache::progressive_preview();
    let mut ai_native = None;
    let mut refine = None;
    while let Some(work) = mailbox.next(&mut refine) {
        match work {
            Work::Fit(mut request) => {
                // Detail textures are invalidated by a new edit. Release the
                // full-sensor native guide and previous window before fit
                // scratch is allocated, then reuse a fresh guide across pans.
                native = viewport::NativeHeadCache::progressive_preview();
                ai_native = None;
                let profile_changed = settings.profile != request.settings.profile
                    || settings.creative_look != request.settings.creative_look;
                let denoise_changed = denoise::identity_changed(&settings, &request.settings);
                settings = request.settings.clone();
                proof = request.proof.clone();
                if profile_changed {
                    renderer =
                        rpe_catalog::dcp::renderer_for(catalog.as_deref(), &raw, &path, &settings)
                            .map_err(|error| error.to_string())?;
                }
                if bounded_fit_enabled() {
                    settings.set_edge_demosaic(false);
                    settings.sharpen.amount = 0.0;
                }
                full_size = viewport::full_size(&raw, &settings);
                if profile_changed || denoise_changed || !head.matches_settings(&raw, &settings) {
                    drop(reduced.take());
                    head = denoise::prepare(
                        &source,
                        &mut fit,
                        &renderer,
                        &raw,
                        &settings,
                        &cold_cancel,
                    )?;
                    reduced = fit.reduced(&renderer, &head, &raw, &settings, Some(&cold_cancel));
                }
                let working = reduced.as_ref().filter(|_| request.interactive);
                request.interactive = working.is_some();
                if let Some(preview) = render_fit(
                    &mut fit,
                    &renderer,
                    working.unwrap_or(&head),
                    &raw,
                    &settings,
                    full_size,
                    &request,
                    &cold_cancel,
                )? {
                    mailbox.publish_fit(preview, repaint);
                }
                if request.interactive {
                    request.interactive = false;
                    refine = Some(request);
                }
            }
            Work::Export(job) => {
                native = viewport::NativeHeadCache::progressive_preview();
                ai_native = None;
                drop(reduced.take());
                drop(head);
                drop(fit);
                log_footprint("export_start");
                let result =
                    rpe_catalog::dcp::renderer_for(catalog.as_deref(), &raw, &path, &job.settings)
                        .map_err(|e| e.to_string())
                        .and_then(|renderer| {
                            export::render(
                                &renderer,
                                &raw,
                                &job.settings,
                                Some(&source),
                                &export::source_name(&path, frame, catalog.is_some(), &job.name),
                                job.quality,
                                &job.cancel,
                                |value| {
                                    *job.progress.lock().unwrap() = value;
                                    repaint.request_repaint();
                                },
                            )
                        });
                log_footprint("export_finish");
                let mut queue = mailbox.queue.lock().unwrap();
                if queue
                    .export_cancel
                    .as_ref()
                    .is_some_and(|cancel| Arc::ptr_eq(cancel, &job.cancel))
                {
                    queue.export_cancel = None;
                }
                drop(queue);
                let _ = job.result.send(result);
                repaint.request_repaint();
                if mailbox.cancelled() {
                    return Ok(());
                }
                fit = BoundedPreview::new(MAX_PREVIEW_DIM, MAX_PREVIEW_PIXELS)
                    .map_err(|e| e.to_string())?;
                head =
                    denoise::prepare(&source, &mut fit, &renderer, &raw, &settings, &cold_cancel)?;
                reduced = fit.reduced(&renderer, &head, &raw, &settings, Some(&cold_cancel));
            }
            Work::Selection(request) => {
                // Reclaim the native-window guide before allocating the
                // selection render's bounded scratch.
                native = viewport::NativeHeadCache::progressive_preview();
                ai_native = None;
                #[cfg(target_os = "ios")]
                let result = match rpe_catalog::dcp::renderer_for(
                    catalog.as_deref(),
                    &raw,
                    &path,
                    &request.settings,
                ) {
                    Ok(renderer) => selection::run(
                        &renderer,
                        &raw,
                        &spiteroom_ios_bridge::subject::Vision,
                        &request,
                        frame as u32,
                    ),
                    Err(_) => SelectionResult {
                        id: request.id,
                        component: Err(spiteroom_ios_bridge::subject::SelectionError::Render),
                    },
                };
                #[cfg(not(target_os = "ios"))]
                let result = SelectionResult {
                    id: request.id,
                    component: Err(spiteroom_ios_bridge::subject::SelectionError::Vision),
                };
                if !mailbox.cancelled() && mailbox.queue.lock().unwrap().selection.publish(result) {
                    repaint.request_repaint();
                }
            }
            Work::Detail(request) => {
                mailbox.bind_cancellation(request.cancel_flag());
                mailbox.bind_cancellation(request.setup_cancel_flag());
                let result = detail::render(
                    &renderer,
                    &mut native,
                    &raw,
                    &settings,
                    full_size,
                    &request,
                    proof.as_ref(),
                    &mut ai_native,
                    &source,
                );
                let image = result.unwrap_or_else(|error| {
                    if !request.cancelled() {
                        crate::log(&format!("[ios-prototype] detail failed: {error}"));
                    }
                    None
                });
                if !mailbox.cancelled()
                    && mailbox.queue.lock().unwrap().detail.finish(&request, image)
                {
                    repaint.request_repaint();
                }
            }
        }
    }
    Ok(())
}

fn render_fit(
    fit: &mut BoundedPreview,
    renderer: &CpuRenderer,
    head: &PreviewHead,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    (full_width, full_height): (usize, usize),
    request: &FitRequest,
    lifecycle_cancel: &AtomicBool,
) -> Result<Option<Preview>, String> {
    // Cheap interactive frames may survive a newer slider submission, but
    // every render responds to native interruption.
    let cancel = Some(if request.interactive {
        lifecycle_cancel
    } else {
        request.cancel.as_ref()
    });
    let convert = request.proof.as_ref().map(proof_converter);
    let output = convert
        .as_ref()
        .map(|convert| convert as &rpe_core::render::OutputTransform<'_>);
    let (image, screen_rgba, mask_coverage) = if let Some(index) = request.mask {
        match fit
            .render_with_mask_output(renderer, head, raw, settings, (index, output), cancel)
            .map_err(|error| error.to_string())?
        {
            Some(preview) => (
                Some(preview.image),
                preview.screen.map(|screen| screen.rgba),
                Some((index, preview.coverage)),
            ),
            None => (None, None, None),
        }
    } else if let Some(output) = output {
        match fit
            .render_pair(renderer, head, raw, settings, output, cancel)
            .map_err(|error| error.to_string())?
        {
            Some((original, screen)) => (Some(original), Some(screen.rgba), None),
            None => (None, None, None),
        }
    } else {
        (
            fit.render(renderer, head, raw, settings, cancel)
                .map_err(|error| error.to_string())?,
            None,
            None,
        )
    };
    if image.is_none() && !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err("Could not develop the sensor preview".into());
    }
    let elapsed_ms = request.issued_at.elapsed().as_secs_f64() * 1000.0;
    Ok(image.map(|image| Preview {
        id: request.id,
        exposure: settings.exposure,
        contrast: settings.contrast,
        as_shot: raw.as_shot_wb_label(settings),
        fine_detail_supported: rpe_core::render::demosaic::supported(&raw.metadata),
        width: image.width,
        height: image.height,
        full_width,
        full_height,
        oriented_size: viewport::full_size(
            raw,
            &DevelopSettings {
                orientation: settings.orientation,
                ..Default::default()
            },
        ),
        crop: settings.crop,
        orientation: settings.orientation,
        interactive: request.interactive,
        supports_native_detail: if settings.ai_denoise.requested() {
            viewport::supports_ai(settings)
        } else {
            viewport::supports(settings)
        },
        supports_reduced_detail: viewport::supports_reduced(settings),
        rgba: image.rgba,
        screen_rgba,
        mask_coverage,
        timing: Timing {
            cold_ms: (request.id == 0).then_some(elapsed_ms),
            slider_ms: (request.id != 0).then_some(elapsed_ms),
            peak_mib: peak_footprint_mib(),
            issued_at: request.issued_at,
        },
    }))
}

/// Apply the shared ICC transform to float RGB before the engine quantizes.
fn proof_converter(
    transform: &rpe_icc::Transform,
) -> impl Fn(&[f32], &mut [f32]) -> rpe_core::Result<()> + Sync + '_ {
    move |source, destination| {
        transform
            .apply(source, destination)
            .map_err(|error| rpe_core::CoreError::OutputColor(error.to_string()))
    }
}

pub fn log_footprint(phase: &str) {
    if let Some((current, peak)) = footprint_mib() {
        crate::log(&format!(
            "[ios-prototype] memory phase={phase} current_mib={current:.1} peak_mib={peak:.1}"
        ));
    }
}

/// Query the kernel's high-water mark, including peaks during transient
/// allocations in the decoder that would be missed by sampling RSS.
pub fn peak_footprint_mib() -> Option<f64> {
    footprint_mib().map(|(_, peak)| peak)
}

#[cfg(all(target_vendor = "apple", target_pointer_width = "64"))]
fn footprint_mib() -> Option<(f64, f64)> {
    use std::mem::{offset_of, size_of};

    const TASK_VM_INFO: i32 = 22;

    // Prefix of Darwin's task_vm_info through its first revision-3 field.
    #[repr(C)]
    struct TaskVmInfo {
        virtual_size: u64,
        region_count: i32,
        page_size: i32,
        resident_through_compressed_lifetime: [u64; 16],
        phys_footprint: u64,
        min_address: u64,
        max_address: u64,
        ledger_phys_footprint_peak: i64,
        remaining: [u64; 64],
    }

    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    }

    let mut info = std::mem::MaybeUninit::<TaskVmInfo>::zeroed();
    let mut words = (size_of::<TaskVmInfo>() / size_of::<i32>()) as u32;
    // SAFETY: task_info takes a writable buffer with its capacity in 32-bit
    // words. mach_task_self_ is the task port initialized by libSystem.
    let result = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            info.as_mut_ptr().cast(),
            &mut words,
        )
    };
    let peak_end = offset_of!(TaskVmInfo, ledger_phys_footprint_peak) + size_of::<i64>();
    if result != 0 || (words as usize) * size_of::<i32>() < peak_end {
        return None;
    }
    // SAFETY: the buffer was zero-initialized and the returned count covers
    // the peak field. All fields accept every integer bit pattern.
    let info = unsafe { info.assume_init() };
    let peak = info.ledger_phys_footprint_peak;
    const MIB: f64 = 1024.0 * 1024.0;
    (peak > 0).then_some((info.phys_footprint as f64 / MIB, peak as f64 / MIB))
}

#[cfg(not(all(target_vendor = "apple", target_pointer_width = "64")))]
fn footprint_mib() -> Option<(f64, f64)> {
    None
}
