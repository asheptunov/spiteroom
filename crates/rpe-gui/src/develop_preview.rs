//! Live develop preview: renders the active RAW through the real pipeline on a
//! background thread, so dragging sliders updates the preview without blocking
//! the UI.
//!
//! Three things keep a slider drag responsive (issue #83):
//!
//!   * **Cached demosaic head.** The worker decodes the RAW once, then caches
//!     the [`WorkingImage`] per resolution and mosaic reconstruction.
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
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use crate::denoise_preview::{requested as denoise_requested, DenoiseStatus};
use egui::{Context, TextureHandle};
use rpe_catalog::{AssetId, DevelopVersionId};
use rpe_core::{
    decode_frame, AiPlate, CpuRenderer, DecodedRaw, DevelopSettings, RenderParams, RenderedImage,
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
pub struct PreviewOptions<'a> {
    /// Set only when the display can composite a native refinement.
    pub visible: Option<native::Visible>,
    pub catalog: Option<&'a Path>,
    /// Which frame of a roll file the asset is. The asset id already tells
    /// frames apart, so it is not part of the request identity.
    pub frame: u32,
    pub downsample: Option<usize>,
    pub sharpen_mask: bool,
    pub mask_overlay: Option<usize>,
}

type RenderPassOutput = (
    RenderedImage,
    RgbHistogram,
    usize,
    Option<(usize, RenderedMaskCoverage)>,
    Option<Vec<u8>>, // screen-only texture pixels
);
type RenderPassResult = Result<RenderPassOutput, String>;

/// A render request handed to the worker. It carries no `DevelopVersionId` —
/// the worker receives the source path, catalog location and edits.
/// The *version* only matters for the
/// UI-side cache identity (see [`RequestKey`]/[`LivePreview::shown`]), which
/// is reconstructed from the `RequestKey` in `self.requested` once the render
/// lands, not from this struct.
#[derive(Clone)]
struct Request {
    window: Option<native::Window>,
    reuse_base: Option<u64>,
    screen: Option<rpe_icc::Transform>,
    catalog: Option<PathBuf>,
    generation: u64,
    id: AssetId,
    path: PathBuf,
    frame: u32,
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
    retry_ai: bool,
    download_ai: Option<crate::denoise_job::Download>,
    cancel_ai: bool,
}

/// A finished render coming back from the worker. The histogram is computed on
/// the worker thread (off the UI) so it's free for the view to draw each frame.
/// A single request can yield two responses (proxy then full or native patch),
/// both tagged with the same `generation`.
struct Response {
    generation: u64,
    short_white: Option<(rpe_core::Profile, [f32; 3])>,
    result: Result<native::Frame, String>,
    /// Wall-clock time of the render pass that produced this response (the
    /// settings-dependent tail only, not decode), for the debug overlay.
    render_ms: f32,
    finished: bool,
    denoise: DenoiseStatus,
    status_only: bool,
}

impl Response {
    fn status(generation: u64, denoise: DenoiseStatus) -> Self {
        Self {
            generation,
            short_white: None,
            result: Err(String::new()),
            render_ms: 0.0,
            finished: true,
            denoise,
            status_only: true,
        }
    }
}

/// Requests waiting for a busy worker. Past this, the newest edit is sent on a
/// later frame, so holding a key cannot grow the queue.
const REQUEST_DEPTH: usize = 8;

/// The background render worker's UI-side handles.
struct Worker {
    tx: SyncSender<Request>,
    rx: Receiver<Response>,
}

#[derive(Clone, PartialEq)]
struct RequestKey {
    window: Option<native::Window>,
    catalog: Option<PathBuf>,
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
    /// Edited sRGB pixels for clipping, scopes and the white balance picker.
    shown_rgba: Option<(usize, usize, Vec<u8>)>,
    /// Exact effective coverage delivered with the currently shown photo.
    shown_mask_overlay: Option<(usize, RenderedMaskCoverage)>,
    /// Histogram of the currently-shown render (matches `texture`/`shown`).
    histogram: Option<RgbHistogram>,
    native: native::View,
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
    status: PreviewStatus,
    /// Cancel flag for the in-flight request; tripped when a newer edit supersedes.
    cancel: Option<Arc<AtomicBool>>,
    /// Duration of the most recently accepted render pass, for the debug
    /// overlay. When a generation lands in two passes (proxy then full) within
    /// one `poll`, this ends up holding the full pass's duration, since it's
    /// overwritten as responses drain in arrival order — that's intended, not
    /// a bug to "fix" by keeping the proxy timing around.
    last_render_ms: Option<f32>,
}

#[derive(Default)]
struct PreviewStatus {
    screen: Option<rpe_icc::Transform>,
    error: Option<String>,
    denoise: DenoiseStatus,
    retry_ai: bool,
    download_ai: Option<crate::denoise_job::Download>,
    cancel_ai: bool,
    ai_gate: Arc<crate::denoise_job::DenoiseGate>,
}

impl Drop for LivePreview {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

// Bind pixels, statistics and white balance to the displayed source even
// while a different version or path is loading.
fn shows_source(
    preview: &LivePreview,
    id: AssetId,
    version: DevelopVersionId,
    path: &Path,
) -> bool {
    preview
        .shown
        .as_ref()
        .is_some_and(|(shown_id, shown_version, shown_path)| {
            *shown_id == id && *shown_version == version && shown_path == path
        })
}

impl LivePreview {
    /// Render `settings` for `id`'s `version` at `downsample` (`None`: the
    /// default resolution cap) if anything changed, and absorb any finished
    /// render. `sharpen_mask` swaps the photo for the sharpening mask overlay
    /// while held. Call once per frame from the develop view.
    ///
    /// Asset and version together identify a cached edit.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        ctx: &Context,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
        settings: &DevelopSettings,
        options: PreviewOptions<'_>,
    ) {
        let PreviewOptions {
            visible,
            catalog,
            frame,
            downsample,
            sharpen_mask,
            mask_overlay,
        } = options;
        self.ensure_worker(ctx);
        self.poll(ctx);

        let mut desired = RequestKey {
            window: None,
            catalog: catalog.map(Path::to_owned),
            id,
            version,
            path: path.to_path_buf(),
            settings: settings.clone(),
            downsample,
            sharpen_mask,
            mask_overlay,
        };
        desired.window = native::window(self, &desired, visible);
        if self.requested.as_ref() != Some(&desired) && !self.shown_suffices(&desired) {
            self.generation += 1;
            // Abandon the previous in-flight render — it's now superseded.
            if let Some(c) = &self.cancel {
                c.store(true, Ordering::Relaxed);
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let req = Request {
                window: desired.window,
                reuse_base: self.native.reuse(self.requested.as_ref(), &desired),
                screen: self.status.screen.clone(),
                catalog: desired.catalog.clone(),
                generation: self.generation,
                id,
                path: desired.path.clone(),
                frame,
                settings: settings.clone(),
                downsample,
                sharpen_mask,
                mask_overlay,
                cancel: cancel.clone(),
                retry_ai: self.status.retry_ai,
                download_ai: self.status.download_ai,
                cancel_ai: self.status.cancel_ai,
            };
            let reuse = req.reuse_base.is_some();
            if let Some(w) = &self.worker {
                if w.tx.try_send(req).is_ok() {
                    self.cancel = Some(cancel);
                    self.requested = Some(desired);
                    self.in_flight = true;
                    // A same-recipe pan can deliver just a patch. Keep its
                    // matching base mask until a new whole frame replaces it.
                    if !reuse {
                        self.shown_mask_overlay = None;
                    }
                    self.status = PreviewStatus {
                        screen: self.status.screen.clone(),
                        ai_gate: self.status.ai_gate.clone(),
                        denoise: if denoise_requested(settings) {
                            DenoiseStatus::Pending
                        } else {
                            DenoiseStatus::Off
                        },
                        ..Default::default()
                    };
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
        if !shows_source(self, id, version, path) {
            return None;
        }
        self.texture.as_ref()
    }

    /// The histogram of the currently-shown render for `id`'s `version`, if any.
    pub fn histogram(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
    ) -> Option<&RgbHistogram> {
        if !shows_source(self, id, version, path) {
            return None;
        }
        self.histogram.as_ref()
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
        if !shows_source(self, id, version, path) {
            return None;
        }
        self.shown_rgba
            .as_ref()
            .map(|(w, h, buf)| (*w, *h, buf.as_slice()))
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
        if !shows_source(self, id, version, path) {
            return None;
        }
        self.shown_mask_overlay
            .as_ref()
            .filter(|(index, _)| *index == mask_index)
            .map(|(_, coverage)| coverage)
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
        if !shows_source(self, id, version, path) {
            return None;
        }
        self.native.geometry.map(|(size, _)| size)
    }

    /// Always describe the actual pixels on screen. The request may already
    /// be targeting the opposite side of a crop transition.
    pub(crate) fn shown_crop_for(&self, texture: egui::TextureId) -> Option<rpe_core::Crop> {
        if self.texture.as_ref()?.id() != texture {
            return None;
        }
        self.native.geometry?.1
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
        self.requested
            .as_ref()
            .is_some_and(|key| key.covers_zoom(desired, want, self.in_flight))
            && shows_source(self, desired.id, desired.version, &desired.path)
            && self.shown_downsample.is_some_and(|have| have <= want)
    }

    /// The last render error, if the most recent attempt failed.
    pub fn error(&self) -> Option<&str> {
        self.status.error.as_deref()
    }

    /// Retry an unchanged edit after its profile or AI resources become available.
    pub(crate) fn invalidate(&mut self) {
        self.requested = None;
        self.native.short_white = None;
    }

    pub(crate) fn denoise_status_for(
        &self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
        settings: &DevelopSettings,
    ) -> DenoiseStatus {
        if !denoise_requested(settings) {
            return DenoiseStatus::Off;
        }
        match &self.requested {
            Some(key)
                if key.id == id
                    && key.version == version
                    && key.path == path
                    && key.settings == *settings =>
            {
                self.status.denoise.clone()
            }
            _ => DenoiseStatus::Pending,
        }
    }

    /// Retry preparation without changing saved edits or adding an undo entry.
    pub(crate) fn retry_denoise(&mut self, download: Option<crate::denoise_job::Download>) {
        self.invalidate();
        self.status = PreviewStatus {
            retry_ai: true,
            screen: self.status.screen.clone(),
            download_ai: download,
            ai_gate: self.status.ai_gate.clone(),
            ..Default::default()
        };
    }

    pub(crate) fn cancel_denoise(&mut self) {
        self.requested = None;
        self.status.cancel_ai = true;
    }

    fn ensure_worker(&mut self, ctx: &Context) {
        if self.worker.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::sync_channel::<Request>(REQUEST_DEPTH);
        let (resp_tx, resp_rx) = mpsc::channel::<Response>();
        let ctx = ctx.clone();
        let gate = self.status.ai_gate.clone();
        thread::spawn(move || worker_loop(req_rx, resp_tx, ctx, gate));
        self.worker = Some(Worker {
            tx: req_tx,
            rx: resp_rx,
        });
    }
}

pub(crate) fn denoise_gate(preview: &LivePreview) -> Arc<crate::denoise_job::DenoiseGate> {
    preview.status.ai_gate.clone()
}
pub(crate) fn set_denoise_gate(
    preview: &mut LivePreview,
    gate: Arc<crate::denoise_job::DenoiseGate>,
) {
    debug_assert!(
        preview.worker.is_none(),
        "inject the gate before starting a worker"
    );
    preview.status.ai_gate = gate;
}

#[path = "develop_preview_native.rs"]
pub(crate) mod native;
#[path = "develop_preview_recovery.rs"]
mod recovery;
#[path = "develop_preview_screen.rs"]
mod screen;
#[path = "develop_preview_worker.rs"]
mod worker;
pub(crate) use screen::set_screen;
use worker::worker_loop;
#[cfg(test)]
use worker::{render_pass, Caches};

#[cfg(test)]
#[path = "develop_preview_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "edit_fidelity_develop_tests.rs"]
mod fidelity_tests;

#[cfg(test)]
#[path = "develop_preview_denoise_tests.rs"]
mod denoise_tests;

#[cfg(test)]
#[path = "develop_preview_stress_tests.rs"]
mod stress_tests;
