//! Live develop preview: renders the active RAW through the real pipeline on a
//! background thread, so dragging sliders updates the preview without blocking
//! the UI.
//!
//! Three things keep a slider drag responsive (issue #83):
//!
//!   * **Cached demosaic head.** The worker decodes the RAW once, then caches
//!     the *edit-invariant* [`WorkingImage`] (demosaic output) per resolution.
//!     A tone/color/exposure/WB edit only re-runs the cheap settings-dependent
//!     tail ([`CpuRenderer::render_working`]), skipping the expensive demosaic.
//!   * **Proxy-then-full.** While edits keep arriving (an active drag) the
//!     worker renders a small low-res proxy for instant feedback; once edits
//!     settle it refines to the full-resolution pass.
//!   * **Coalescing + cancellation.** Queued requests are drained to the newest,
//!     and each in-flight render carries a cancel flag the UI trips the moment a
//!     newer edit supersedes it — so the worker never finishes a render nobody
//!     will show.
//!
//! The worker also caches the decoded RAW per asset/path (decode is the
//! expensive part), and each request carries a monotonic `generation` so the UI
//! ignores results from edits that have since been superseded.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use egui::{Context, TextureHandle};
use rpe_ai::fdncnn::{denoise_tiled, Fdncnn};
use rpe_catalog::{AssetId, DevelopVersionId};
use rpe_core::{
    decode, AiPlate, CpuRenderer, DecodedRaw, DevelopSettings, RenderParams, RenderedImage,
    RenderedMaskCoverage, RgbHistogram, WorkingImage,
};

use crate::textures::rgba_to_texture;

/// Longest-side cap for the full-quality interactive render, used when the view
/// hasn't asked for a specific resolution yet.
const PREVIEW_MAX_DIM: usize = 1600;

/// Longest-side cap for the fast proxy pass shown mid-drag. Smaller = snappier
/// interim feedback; the full pass follows once edits settle.
const PROXY_MAX_DIM: usize = 800;

/// Bin count for the develop histogram (one per 8-bit output level).
const HISTOGRAM_BINS: usize = 256;

#[derive(Clone, Copy, Default)]
pub struct PreviewOptions {
    pub downsample: Option<usize>,
    pub sharpen_mask: bool,
    pub mask_overlay: Option<usize>,
}

type RenderPassOutput = (
    RenderedImage,
    RgbHistogram,
    usize,
    Option<(usize, RenderedMaskCoverage)>,
);
type RenderPassResult = Result<RenderPassOutput, String>;

/// A render request handed to the worker. It carries no `DevelopVersionId` —
/// the worker only needs `id`/`path` (for the decode cache) and `settings`
/// (the fully-resolved state to render); the *version* only matters for the
/// UI-side cache identity (see [`RequestKey`]/[`LivePreview::shown`]), which
/// is reconstructed from the `RequestKey` in `self.requested` once the render
/// lands, not from this struct.
struct Request {
    generation: u64,
    id: AssetId,
    path: PathBuf,
    settings: DevelopSettings,
    /// Explicit render downsample (the zoomed view knows how much resolution
    /// it needs); `None` falls back to the [`PREVIEW_MAX_DIM`] cap.
    downsample: Option<usize>,
    /// Render the sharpening mask overlay instead of the photo (the Detail
    /// panel's held-modifier Masking preview).
    sharpen_mask: bool,
    /// Active mask whose exact coverage should accompany the photo render.
    mask_overlay: Option<usize>,
    /// Tripped by the UI when a newer edit supersedes this one, so an in-flight
    /// render abandons instead of finishing work nobody will show.
    cancel: Arc<AtomicBool>,
}

/// A finished render coming back from the worker. The histogram is computed on
/// the worker thread (off the UI) so it's free for the view to draw each frame.
/// The downsample actually used lets the UI recover full-resolution dimensions
/// (`rendered x downsample`) for the zoom readout. A single request can yield
/// two responses (proxy then full), both tagged with the same `generation`.
struct Response {
    generation: u64,
    result: RenderPassResult,
    /// Wall-clock time of the render pass that produced this response (the
    /// settings-dependent tail only, not decode), for the debug overlay.
    render_ms: f32,
}

/// The background render worker's UI-side handles.
struct Worker {
    tx: Sender<Request>,
    rx: Receiver<Response>,
}

#[derive(Clone, PartialEq)]
struct RequestKey {
    id: AssetId,
    version: DevelopVersionId,
    path: PathBuf,
    settings: DevelopSettings,
    downsample: Option<usize>,
    sharpen_mask: bool,
    mask_overlay: Option<usize>,
}

/// Drives the live preview: requests renders as edits change and exposes the
/// latest texture. Created lazily - the worker thread starts on first use, so a
/// headless [`Default`] instance (e.g. in tests) spawns nothing.
#[derive(Default)]
pub struct LivePreview {
    worker: Option<Worker>,
    texture: Option<TextureHandle>,
    /// Raw RGBA bytes + dims backing `texture` (matches `texture`/`shown`).
    /// Retained so overlays (clipping) can classify the exact same buffer the
    /// user is looking at, without a second render call.
    shown_rgba: Option<(usize, usize, Vec<u8>)>,
    /// Exact effective coverage delivered with the currently shown photo.
    shown_mask_overlay: Option<(usize, RenderedMaskCoverage)>,
    /// Histogram of the currently-shown render (matches `texture`/`shown`).
    histogram: Option<RgbHistogram>,
    /// Full-resolution pixel size of the shown render (rendered dims x the
    /// downsample used) - the zoom view's reference for 100%.
    full_size: Option<egui::Vec2>,
    /// Downsample of the shown render, to skip re-renders that would only
    /// produce a *coarser* image than the one on screen.
    shown_downsample: Option<usize>,
    /// The asset/version/path the current `texture` reflects. The version id
    /// is part of the identity so switching Develop versions of the same
    /// asset never shows the previous version's stale render (#276).
    shown: Option<(AssetId, DevelopVersionId, PathBuf)>,
    /// Bumped each time `poll` accepts a new frame (proxy or full) into
    /// `texture`/`shown_rgba`. A cheap identity for "did the shown buffer
    /// change" — cache invalidation (e.g. the clip overlay texture) keys off
    /// this instead of hashing the RGBA buffer itself.
    shown_generation: u64,
    /// The latest request we sent.
    requested: Option<RequestKey>,
    generation: u64,
    in_flight: bool,
    error: Option<String>,
    /// Cancel flag for the in-flight request; tripped when a newer edit supersedes.
    cancel: Option<Arc<AtomicBool>>,
    /// Duration of the most recently accepted render pass, for the debug
    /// overlay. When a generation lands in two passes (proxy then full) within
    /// one `poll`, this ends up holding the full pass's duration, since it's
    /// overwritten as responses drain in arrival order — that's intended, not
    /// a bug to "fix" by keeping the proxy timing around.
    last_render_ms: Option<f32>,
}

impl LivePreview {
    /// Render `settings` for `id`'s `version` at `downsample` (`None`: the
    /// default resolution cap) if anything changed, and absorb any finished
    /// render. `sharpen_mask` swaps the photo for the sharpening mask overlay
    /// while held. Call once per frame from the develop view.
    ///
    /// `version` (added for #276, alongside `id`) is why this crosses
    /// clippy's default argument-count threshold; the two together are the
    /// full cache identity (see `RequestKey`) and splitting them into a
    /// wrapper type would only move the same five call sites' worth of
    /// destructuring elsewhere, not reduce it.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        ctx: &Context,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
        settings: &DevelopSettings,
        options: PreviewOptions,
    ) {
        let PreviewOptions {
            downsample,
            sharpen_mask,
            mask_overlay,
        } = options;
        self.ensure_worker(ctx);
        self.poll(ctx);

        let desired = RequestKey {
            id,
            version,
            path: path.to_path_buf(),
            settings: settings.clone(),
            downsample,
            sharpen_mask,
            mask_overlay,
        };
        if self.requested.as_ref() != Some(&desired) && !self.shown_suffices(&desired) {
            self.generation += 1;
            // Abandon the previous in-flight render — it's now superseded.
            if let Some(c) = &self.cancel {
                c.store(true, Ordering::Relaxed);
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let req = Request {
                generation: self.generation,
                id,
                path: desired.path.clone(),
                settings: settings.clone(),
                downsample,
                sharpen_mask,
                mask_overlay,
                cancel: cancel.clone(),
            };
            if let Some(w) = &self.worker {
                if w.tx.send(req).is_ok() {
                    self.cancel = Some(cancel);
                    self.requested = Some(desired);
                    self.in_flight = true;
                    // Never show coverage from an older settings generation
                    // while the matching photo/coverage pair is in flight.
                    self.shown_mask_overlay = None;
                    self.error = None;
                }
            }
        }

        // Repaint until the worker answers - channel sends don't wake egui on
        // their own (the worker also nudges us via `request_repaint`).
        if self.in_flight {
            ctx.request_repaint();
        }
    }

    /// The rendered texture for `id`'s `version`, or `None` if we haven't
    /// produced one for this asset+version yet (the caller can fall back to
    /// the embedded JPEG). Keying on `version` too keeps two Develop versions
    /// of the same asset from ever showing each other's stale render (#276).
    pub fn texture_for(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
    ) -> Option<&TextureHandle> {
        match &self.shown {
            Some((sid, sversion, shown_path))
                if *sid == id && *sversion == version && shown_path == path =>
            {
                self.texture.as_ref()
            }
            _ => None,
        }
    }

    /// The histogram of the currently-shown render for `id`'s `version`, if any.
    pub fn histogram(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
    ) -> Option<&RgbHistogram> {
        match &self.shown {
            Some((sid, sversion, shown_path))
                if *sid == id && *sversion == version && shown_path == path =>
            {
                self.histogram.as_ref()
            }
            _ => None,
        }
    }

    /// The raw RGBA bytes + dims backing the currently-shown texture for
    /// `id`'s `version`, if any - the same buffer `texture_for` was uploaded
    /// from, so a clip overlay computed from this always aligns with what's
    /// on screen. `None` before the first real render lands (e.g. while
    /// showing the fallback embedded-JPEG texture).
    pub fn rgba_for(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
    ) -> Option<(usize, usize, &[u8])> {
        match &self.shown {
            Some((sid, sversion, shown_path))
                if *sid == id && *sversion == version && shown_path == path =>
            {
                self.shown_rgba
                    .as_ref()
                    .map(|(w, h, buf)| (*w, *h, buf.as_slice()))
            }
            _ => None,
        }
    }

    /// Exact effective mask coverage matching the currently shown photo's
    /// `version`, if any — keyed the same way as `texture_for`/`histogram`/etc
    /// so coverage from one Develop version never leaks into another (#276).
    pub fn mask_coverage_for(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
        mask_index: usize,
    ) -> Option<&RenderedMaskCoverage> {
        match &self.shown {
            Some((shown_id, shown_version, shown_path))
                if *shown_id == id && *shown_version == version && shown_path == path =>
            {
                self.shown_mask_overlay
                    .as_ref()
                    .filter(|(index, _)| *index == mask_index)
                    .map(|(_, coverage)| coverage)
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_mask_coverage_for_test(
        &mut self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
        mask_index: usize,
        coverage: RenderedMaskCoverage,
    ) {
        self.shown = Some((id, version, path.to_path_buf()));
        self.shown_mask_overlay = Some((mask_index, coverage));
        self.shown_generation += 1;
    }

    /// Cheap identity for the currently-shown RGBA buffer, bumped whenever
    /// `texture`/`shown_rgba` are replaced. Lets a derived overlay (e.g. the
    /// clipping overlay texture) know when it must rebuild without hashing the
    /// buffer or re-deriving on every frame.
    pub fn shown_generation(&self) -> u64 {
        self.shown_generation
    }

    /// Full-resolution pixel size of the shown render for `id`'s `version`, if
    /// any - what the zoom view treats as 100%.
    pub fn full_size_for(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
    ) -> Option<egui::Vec2> {
        match &self.shown {
            Some((sid, sversion, shown_path))
                if *sid == id && *sversion == version && shown_path == path =>
            {
                self.full_size
            }
            _ => None,
        }
    }

    /// Whether a render is currently in flight.
    pub fn is_rendering(&self) -> bool {
        self.in_flight
    }

    /// Duration of the most recently accepted render pass, in milliseconds.
    pub fn last_render_ms(&self) -> Option<f32> {
        self.last_render_ms
    }

    /// Whether the shown render already covers `desired`: same asset/path and
    /// settings, at least as fine as the downsample asked for. Zooming *out*
    /// then asks for nothing new - painting downscales the finer texture for
    /// free, and a re-render would only produce a worse image.
    fn shown_suffices(&self, desired: &RequestKey) -> bool {
        let Some(want) = desired.downsample else {
            return false;
        };
        self.requested.as_ref().is_some_and(|requested| {
            requested.id == desired.id
                && requested.version == desired.version
                && requested.path == desired.path
                && requested.settings == desired.settings
                && requested.sharpen_mask == desired.sharpen_mask
                && requested.mask_overlay == desired.mask_overlay
        }) && self.shown.as_ref().is_some_and(|(id, version, path)| {
            *id == desired.id && *version == desired.version && path == &desired.path
        }) && self.shown_downsample.is_some_and(|have| have <= want)
    }

    /// The last render error, if the most recent attempt failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Drain finished renders, uploading the newest non-stale one as a texture.
    /// Both the proxy and full passes of the current generation land here; each
    /// replaces the previous texture, so the view refines proxy → full in place.
    fn poll(&mut self, ctx: &Context) {
        let Some(w) = &self.worker else {
            return;
        };
        while let Ok(resp) = w.rx.try_recv() {
            if resp.generation != self.generation {
                continue; // superseded by a newer edit
            }
            self.in_flight = false;
            self.last_render_ms = Some(resp.render_ms);
            match resp.result {
                Ok((img, hist, downsample, mask_overlay)) => {
                    // One reused texture slot (single active asset); the old
                    // handle drops when replaced, so it's intentionally not
                    // keyed per asset like the thumbnail store is.
                    self.texture = Some(rgba_to_texture(
                        ctx,
                        "develop-preview",
                        [img.width, img.height],
                        &img.rgba,
                    ));
                    self.shown_rgba = Some((img.width, img.height, img.rgba));
                    self.shown_mask_overlay = mask_overlay;
                    self.shown_generation = self.shown_generation.wrapping_add(1);
                    self.histogram = Some(hist);
                    self.full_size = Some(egui::vec2(
                        (img.width * downsample) as f32,
                        (img.height * downsample) as f32,
                    ));
                    self.shown_downsample = Some(downsample);
                    self.shown = self
                        .requested
                        .as_ref()
                        .map(|key| (key.id, key.version, key.path.clone()));
                    // `error` was already cleared when this request was sent.
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    fn ensure_worker(&mut self, ctx: &Context) {
        if self.worker.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<Request>();
        let (resp_tx, resp_rx) = mpsc::channel::<Response>();
        let ctx = ctx.clone();
        thread::spawn(move || worker_loop(req_rx, resp_tx, ctx));
        self.worker = Some(Worker {
            tx: req_tx,
            rx: resp_rx,
        });
    }
}

/// Per-asset worker caches: the decoded RAW (decode is the costly one-time step)
/// and up to two demosaic heads — the proxy- and full-resolution
/// [`WorkingImage`]s — reused across edits so a slider drag only re-runs the
/// cheap tail. Heads are keyed by downsample; switching assets clears them.
#[derive(Default)]
struct Caches {
    decoded: Option<(AssetId, DecodedRaw)>,
    heads: Vec<(AssetId, usize, WorkingImage)>,
    ai_model: Option<Fdncnn>,
    ai_model_path: Option<PathBuf>,
    ai_plate: Option<(AssetId, usize, AiPlate)>,
}

impl Caches {
    /// Decode `id` if it isn't already cached; clears stale heads on a switch.
    fn ensure_decoded(&mut self, id: AssetId, path: &Path) -> Result<(), String> {
        if self.decoded.as_ref().map(|(i, _)| *i) != Some(id) {
            let decoded = decode(path).map_err(|e| e.to_string())?;
            self.decoded = Some((id, decoded));
            self.heads.clear();
            self.ai_plate = None;
        }
        Ok(())
    }

    fn decoded(&self) -> &DecodedRaw {
        &self.decoded.as_ref().expect("decoded ensured").1
    }
}

fn ensure_ai_plate(
    caches: &mut Caches,
    req: &Request,
    ds: usize,
    width: usize,
    height: usize,
    camera: &[[f32; 3]],
) -> Result<Option<AiPlate>, String> {
    if ds != 1 || !req.settings.ai_denoise.enabled {
        return Ok(None);
    }
    let Some(path) = std::env::var_os("RPE_AI_FDNCNN_MODEL").map(PathBuf::from) else {
        return Err("AI denoise is enabled, but RPE_AI_FDNCNN_MODEL is not set".to_string());
    };
    if let Some((id, cached_ds, plate)) = &caches.ai_plate {
        if *id == req.id && *cached_ds == ds {
            return Ok(Some(plate.clone()));
        }
    }
    if caches.ai_model_path.as_deref() != Some(path.as_path()) {
        caches.ai_model = Some(Fdncnn::load(&path).map_err(|e| e.to_string())?);
        caches.ai_model_path = Some(path);
    }
    let model = caches
        .ai_model
        .as_mut()
        .ok_or_else(|| "AI denoise model unavailable".to_string())?;
    let plate_rgb = denoise_tiled(model, camera, width, height, 25.0, || {
        req.cancel.load(Ordering::Relaxed)
    })
    .map_err(|e| e.to_string())?;
    let quantized = plate_rgb
        .into_iter()
        .map(|p| {
            [
                (p[0].clamp(0.0, 1.0) * 65535.0).round() as u16,
                (p[1].clamp(0.0, 1.0) * 65535.0).round() as u16,
                (p[2].clamp(0.0, 1.0) * 65535.0).round() as u16,
            ]
        })
        .collect();
    let plate = AiPlate::new(width, height, quantized)
        .ok_or_else(|| "invalid AI denoise plate".to_string())?;
    caches.ai_plate = Some((req.id, ds, plate.clone()));
    Ok(Some(plate))
}

/// Background render loop: decode (cached) → proxy pass → full pass, coalescing
/// and cancelling superseded work.
fn worker_loop(rx: Receiver<Request>, tx: Sender<Response>, ctx: Context) {
    let renderer = CpuRenderer::default();
    let mut caches = Caches::default();
    let mut pending: Option<Request> = None;

    loop {
        let mut req = match pending.take() {
            Some(r) => r,
            None => match rx.recv() {
                Ok(r) => r,
                Err(_) => break, // UI gone
            },
        };
        // Coalesce: skip ahead to the most recent queued request.
        while let Ok(newer) = rx.try_recv() {
            req = newer;
        }

        // Decode (cached). A decode failure is reported; then wait for the next.
        if let Err(e) = caches.ensure_decoded(req.id, &req.path) {
            let _ = tx.send(Response {
                generation: req.generation,
                result: Err(e),
                render_ms: 0.0,
            });
            ctx.request_repaint();
            continue;
        }

        // Target resolution: the view's explicit downsample (e.g. a zoomed-in
        // pass) when it asked for one, else the full-quality cap. The proxy is a
        // coarser pass shown first for instant feedback; when the target is
        // already that coarse (small image / zoomed way out) there's no proxy.
        let full_ds = match req.downsample {
            Some(n) => n.max(1),
            None => RenderParams::for_max_dim(caches.decoded(), PREVIEW_MAX_DIM).downsample,
        };
        let proxy_ds =
            full_ds.max(RenderParams::for_max_dim(caches.decoded(), PROXY_MAX_DIM).downsample);

        // Proxy pass: a fast, low-res render for instant feedback while dragging.
        if proxy_ds != full_ds {
            let started = Instant::now();
            match render_pass(&renderer, &mut caches, &req, proxy_ds) {
                Some(result) => {
                    if tx
                        .send(Response {
                            generation: req.generation,
                            result,
                            render_ms: started.elapsed().as_secs_f32() * 1000.0,
                        })
                        .is_err()
                    {
                        break;
                    }
                    ctx.request_repaint();
                }
                None => continue, // cancelled — a newer edit is already waiting
            }

            // If a newer edit already arrived, stay responsive: skip the full
            // pass and go straight to it instead of refining stale pixels.
            match rx.try_recv() {
                Ok(newer) => {
                    pending = Some(newer);
                    continue;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => break,
            }
        }

        // Full pass: the settled, full-quality render (or the only pass when the
        // target was already coarse enough that no proxy was worthwhile).
        let started = Instant::now();
        match render_pass(&renderer, &mut caches, &req, full_ds) {
            Some(result) => {
                if tx
                    .send(Response {
                        generation: req.generation,
                        result,
                        render_ms: started.elapsed().as_secs_f32() * 1000.0,
                    })
                    .is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
            None => continue, // cancelled mid-render; loop back to the newer edit
        }
    }
}

/// Render a single pass at downsample `ds`: reuse (or build + cache) the
/// demosaic head for that resolution, then run only the settings-dependent tail.
/// Returns `None` if the request was cancelled mid-render. The decoded RAW must
/// already be cached; the `Result` carries any render error. The returned
/// `usize` echoes `ds` so the UI can recover full-resolution dimensions.
fn render_pass(
    renderer: &CpuRenderer,
    caches: &mut Caches,
    req: &Request,
    ds: usize,
) -> Option<RenderPassResult> {
    let cancel = Some(req.cancel.as_ref());

    // Build (and cache) the demosaic head for this resolution if we lack it.
    if !caches
        .heads
        .iter()
        .any(|(i, d, _)| *i == req.id && *d == ds)
    {
        let params = RenderParams {
            downsample: ds,
            ..Default::default()
        };
        let head = renderer.working_image(caches.decoded(), &params, cancel)?;
        // Keep only the active asset's heads, capped at the two resolutions used.
        caches.heads.retain(|(i, _, _)| *i == req.id);
        if caches.heads.len() >= 2 {
            caches.heads.remove(0);
        }
        caches.heads.push((req.id, ds, head));
    }

    let head_index = caches
        .heads
        .iter()
        .position(|(i, d, _)| *i == req.id && *d == ds)
        .expect("head just ensured");
    let (width, height, camera) = {
        let head = &caches.heads[head_index].2;
        (head.width, head.height, head.camera_rgb().to_vec())
    };
    let plate = match ensure_ai_plate(caches, req, ds, width, height, &camera) {
        Ok(plate) => plate,
        Err(error) => return Some(Err(error)),
    };
    let head = &mut caches.heads[head_index].2;
    renderer.set_ai_plate(head, plate);
    let decoded = &caches.decoded.as_ref().expect("decoded ensured").1;
    let image = if req.sharpen_mask {
        renderer.render_sharpen_mask(head, decoded, &req.settings, cancel)?
    } else {
        renderer.render_working(head, decoded, &req.settings, cancel)?
    };
    let hist = image.histogram(HISTOGRAM_BINS);
    let mask_overlay = if req.sharpen_mask {
        None
    } else if let Some(index) = req.mask_overlay {
        match req.settings.masks.get(index) {
            Some(mask) => Some((
                index,
                renderer.render_mask_coverage(head, decoded, &req.settings, mask, cancel)?,
            )),
            // The active mask may have been removed while a request was
            // queued. The photo still lands; only the stale overlay is absent.
            None => None,
        }
    } else {
        None
    };
    Some(Ok((image, hist, ds, mask_overlay)))
}

#[cfg(test)]
#[path = "develop_preview_tests.rs"]
mod tests;
