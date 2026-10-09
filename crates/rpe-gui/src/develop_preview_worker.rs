//! Cached rendering and proxy/full delivery for the Develop worker.
use super::*;
use crate::denoise_preview::{render_settings, DenoiseCache};

/// Per-asset worker caches: the decoded RAW (decode is the costly one-time step)
/// and up to two demosaic heads — the proxy- and full-resolution
/// [`WorkingImage`]s — reused across edits so a slider drag only re-runs the
/// cheap tail. Heads are keyed by downsample; switching assets clears them.
#[derive(Default)]
pub(super) struct Caches {
    pub(super) decoded: Option<(AssetId, PathBuf, DecodedRaw)>,
    pub(super) heads: Vec<(AssetId, usize, WorkingImage)>,
    pub(super) ai: DenoiseCache,
}

impl Caches {
    /// Decode `id` if it isn't already cached; clears stale heads on a switch.
    pub(super) fn ensure_decoded(&mut self, id: AssetId, path: &Path) -> Result<(), String> {
        if self.decoded.as_ref().map(|(i, p, _)| (*i, p.as_path())) != Some((id, path)) {
            let decoded = decode(path).map_err(|e| e.to_string())?;
            self.decoded = Some((id, path.to_path_buf(), decoded));
            self.heads.clear();
            self.ai = DenoiseCache::default();
        }
        Ok(())
    }

    fn decoded(&self) -> &DecodedRaw {
        &self.decoded.as_ref().expect("decoded ensured").2
    }
}

/// Background render loop: decode (cached) → proxy pass → full pass, coalescing
/// and cancelling superseded work.
pub(super) fn worker_loop(rx: Receiver<Request>, tx: Sender<Response>, ctx: Context) {
    worker_loop_cached(rx, tx, ctx, Caches::default());
}

pub(super) fn worker_loop_cached(
    rx: Receiver<Request>,
    tx: Sender<Response>,
    ctx: Context,
    mut caches: Caches,
) {
    let renderer = CpuRenderer::default();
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

        if req.retry_ai {
            caches.ai = DenoiseCache::default();
        }

        // Decode (cached). A decode failure is reported; then wait for the next.
        if let Err(e) = caches.ensure_decoded(req.id, &req.path) {
            let _ = tx.send(Response {
                generation: req.generation,
                result: Err(e),
                render_ms: 0.0,
                finished: true,
                denoise: DenoiseStatus::Off,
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
                            finished: false,
                            denoise: caches.ai.status.clone(),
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
                        finished: true,
                        denoise: caches.ai.status.clone(),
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
pub(super) fn render_pass(
    renderer: &CpuRenderer,
    caches: &mut Caches,
    req: &Request,
    ds: usize,
) -> Option<RenderPassResult> {
    render_pass_with_ai(renderer, caches, req, ds, |ai, req, ds, head| {
        ai.prepare(&req.settings, ds, head, || {
            req.cancel.load(Ordering::Relaxed)
        })
    })
}

pub(super) fn render_pass_with_ai(
    renderer: &CpuRenderer,
    caches: &mut Caches,
    req: &Request,
    ds: usize,
    prepare: impl FnOnce(&mut DenoiseCache, &Request, usize, &WorkingImage) -> Option<AiPlate>,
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
    let plate = prepare(&mut caches.ai, req, ds, &caches.heads[head_index].2);
    if req.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let settings = render_settings(&req.settings, &caches.ai.status);
    let head = &mut caches.heads[head_index].2;
    renderer.set_ai_plate(head, plate);
    let decoded = &caches.decoded.as_ref().expect("decoded ensured").2;
    let image = if req.sharpen_mask {
        renderer.render_sharpen_mask(head, decoded, &settings, cancel)?
    } else {
        renderer.render_working(head, decoded, &settings, cancel)?
    };
    let hist = image.histogram(HISTOGRAM_BINS);
    let mask_overlay = if req.sharpen_mask {
        None
    } else if let Some(index) = req.mask_overlay {
        match settings.masks.get(index) {
            Some(mask) => Some((
                index,
                renderer.render_mask_coverage(head, decoded, &settings, mask, cancel)?,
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
