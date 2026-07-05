//! Live develop preview: renders the active RAW through the real pipeline on a
//! background thread, so dragging sliders updates the preview without blocking
//! the UI.
//!
//! The worker caches the decoded RAW per asset (decode is the expensive part)
//! and *coalesces* rapid edits — while a render runs, queued requests are
//! drained and only the most recent settings are rendered. Each request carries
//! a monotonic `generation` so the UI ignores results from edits that have
//! since been superseded.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use egui::{Context, TextureHandle};
use rpe_catalog::AssetId;
use rpe_core::{
    decode, CpuRenderer, DecodedRaw, DevelopSettings, RenderParams, RenderedImage, Renderer,
    RgbHistogram,
};

use crate::textures::rgba_to_texture;

/// Longest-side cap for the interactive preview render (downsampled for speed).
const PREVIEW_MAX_DIM: usize = 1600;

/// Bin count for the develop histogram (one per 8-bit output level).
const HISTOGRAM_BINS: usize = 256;

/// A render request handed to the worker.
struct Request {
    generation: u64,
    id: AssetId,
    path: PathBuf,
    settings: DevelopSettings,
}

/// A finished render coming back from the worker. The histogram is computed on
/// the worker thread (off the UI) so it's free for the view to draw each frame.
struct Response {
    generation: u64,
    result: Result<(RenderedImage, RgbHistogram), String>,
}

/// The background render worker's UI-side handles.
struct Worker {
    tx: Sender<Request>,
    rx: Receiver<Response>,
}

#[derive(Clone, PartialEq)]
struct RequestKey {
    id: AssetId,
    path: PathBuf,
    settings: DevelopSettings,
}

/// Drives the live preview: requests renders as edits change and exposes the
/// latest texture. Created lazily — the worker thread starts on first use, so a
/// headless [`Default`] instance (e.g. in tests) spawns nothing.
#[derive(Default)]
pub struct LivePreview {
    worker: Option<Worker>,
    texture: Option<TextureHandle>,
    /// Histogram of the currently-shown render (matches `texture`/`shown`).
    histogram: Option<RgbHistogram>,
    /// The asset/path the current `texture` reflects.
    shown: Option<(AssetId, PathBuf)>,
    /// The latest request we sent.
    requested: Option<RequestKey>,
    generation: u64,
    in_flight: bool,
    error: Option<String>,
}

impl LivePreview {
    /// Render `settings` for `id` if they've changed, and absorb any finished
    /// render. Call once per frame from the develop view.
    pub fn update(&mut self, ctx: &Context, id: AssetId, path: &Path, settings: &DevelopSettings) {
        self.ensure_worker(ctx);
        self.poll(ctx);

        let desired = RequestKey {
            id,
            path: path.to_path_buf(),
            settings: settings.clone(),
        };
        if self.requested.as_ref() != Some(&desired) {
            self.generation += 1;
            let req = Request {
                generation: self.generation,
                id,
                path: desired.path.clone(),
                settings: settings.clone(),
            };
            if let Some(w) = &self.worker {
                if w.tx.send(req).is_ok() {
                    self.requested = Some(desired);
                    self.in_flight = true;
                    self.error = None;
                }
            }
        }

        // Repaint until the worker answers — channel sends don't wake egui on
        // their own (the worker also nudges us via `request_repaint`).
        if self.in_flight {
            ctx.request_repaint();
        }
    }

    /// The rendered texture for `id`, or `None` if we haven't produced one for
    /// this asset yet (the caller can fall back to the embedded JPEG).
    pub fn texture_for(&self, id: AssetId, path: &Path) -> Option<&TextureHandle> {
        match &self.shown {
            Some((sid, shown_path)) if *sid == id && shown_path == path => self.texture.as_ref(),
            _ => None,
        }
    }

    /// The histogram of the currently-shown render for `id`, if any.
    pub fn histogram(&self, id: AssetId, path: &Path) -> Option<&RgbHistogram> {
        match &self.shown {
            Some((sid, shown_path)) if *sid == id && shown_path == path => self.histogram.as_ref(),
            _ => None,
        }
    }

    /// Whether a render is currently in flight.
    pub fn is_rendering(&self) -> bool {
        self.in_flight
    }

    /// The last render error, if the most recent attempt failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Drain finished renders, uploading the newest non-stale one as a texture.
    fn poll(&mut self, ctx: &Context) {
        let Some(w) = &self.worker else {
            return;
        };
        while let Ok(resp) = w.rx.try_recv() {
            if resp.generation != self.generation {
                continue; // superseded by a newer edit
            }
            self.in_flight = false;
            match resp.result {
                Ok((img, hist)) => {
                    // One reused texture slot (single active asset); the old
                    // handle drops when replaced, so it's intentionally not
                    // keyed per asset like the thumbnail store is.
                    self.texture = Some(rgba_to_texture(
                        ctx,
                        "develop-preview",
                        [img.width, img.height],
                        &img.rgba,
                    ));
                    self.histogram = Some(hist);
                    self.shown = self
                        .requested
                        .as_ref()
                        .map(|key| (key.id, key.path.clone()));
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

/// Background render loop: decode (cached per asset) → render → reply.
fn worker_loop(rx: Receiver<Request>, tx: Sender<Response>, ctx: Context) {
    let renderer = CpuRenderer::default();
    let mut cache: Option<(AssetId, PathBuf, DecodedRaw)> = None;
    while let Ok(mut req) = rx.recv() {
        // Coalesce: skip ahead to the most recent queued request.
        while let Ok(newer) = rx.try_recv() {
            req = newer;
        }
        let result = render_one(&renderer, &mut cache, &req);
        if tx
            .send(Response {
                generation: req.generation,
                result,
            })
            .is_err()
        {
            break; // UI gone
        }
        ctx.request_repaint();
    }
}

fn render_one(
    renderer: &CpuRenderer,
    cache: &mut Option<(AssetId, PathBuf, DecodedRaw)>,
    req: &Request,
) -> Result<(RenderedImage, RgbHistogram), String> {
    if cache
        .as_ref()
        .is_none_or(|(id, path, _)| *id != req.id || path != &req.path)
    {
        let decoded = decode(&req.path).map_err(|e| e.to_string())?;
        *cache = Some((req.id, req.path.clone(), decoded));
    }
    let decoded = &cache.as_ref().expect("just populated").2;
    let params = RenderParams::for_max_dim(decoded, PREVIEW_MAX_DIM);
    renderer
        .render(decoded, &req.settings, &params)
        .map(|out| {
            let hist = out.image.histogram(HISTOGRAM_BINS);
            (out.image, hist)
        })
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_key_is_path_sensitive() {
        let settings = DevelopSettings::default();
        let old = RequestKey {
            id: 7,
            path: PathBuf::from("/missing/old.arw"),
            settings: settings.clone(),
        };
        let new = RequestKey {
            id: 7,
            path: PathBuf::from("/recovered/new.arw"),
            settings,
        };

        assert!(old != new);
    }
}
