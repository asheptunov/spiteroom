//! Cached rendering and proxy/full delivery for the Develop worker.
use super::*;
use crate::denoise_preview::{render_settings, DenoiseCache};

/// Per-asset worker caches: the decoded RAW (decode is the costly one-time step)
/// and up to two demosaic heads — the proxy- and full-resolution
/// [`WorkingImage`]s — reused across edits so a slider drag only re-runs the
/// cheap tail. Keys include resolution, padded region and demosaic mode.
#[derive(Default)]
pub(super) struct Caches {
    pub(super) native: native::Cache,
    pub(super) decoded: Option<(AssetId, PathBuf, Arc<DecodedRaw>)>,
    pub(super) heads: Vec<(AssetId, usize, WorkingImage)>,
    pub(super) ai: DenoiseCache,
    pub(super) source_stamp: Option<(u64, Option<std::time::SystemTime>)>,
    /// Roll frame to decode for the asset being prepared.
    pub(super) frame: u32,
}

impl Caches {
    /// Decode `id` if it isn't already cached; clears stale heads on a switch.
    pub(super) fn ensure_decoded(&mut self, id: AssetId, path: &Path) -> Result<(), String> {
        let stamp = std::fs::metadata(path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        if self.decoded.as_ref().map(|(i, p, _)| (*i, p.as_path())) != Some((id, path))
            || stamp != self.source_stamp
        {
            self.ai.reset();
            let decoded = decode_frame(path, self.frame as usize).map_err(|e| e.to_string())?;
            self.decoded = Some((id, path.to_path_buf(), Arc::new(decoded)));
            self.heads.clear();
            self.native = Default::default();
            self.source_stamp = stamp;
        }
        Ok(())
    }

    fn decoded(&self) -> &DecodedRaw {
        &self.decoded.as_ref().expect("decoded ensured").2
    }

    // A half-size head may exceed the Fit retention budget. Reduce it before
    // eviction so the first native edit doesn't reconstruct every sensor pixel.
    pub(super) fn retain_native(&mut self, req: &Request, proxy: usize, scale: usize) {
        if scale != proxy || req.mask_overlay.is_some() || !req.settings.uses_edge_demosaic() {
            self.native.background = None;
        } else if self.native.background.is_none() {
            let source = self.heads.iter().find(|(id, ds, head)| {
                *id == req.id
                    && *ds > 1
                    && *ds < proxy
                    && head.matches_demosaic(self.decoded(), &req.settings)
            });
            if let Some((_, _, head)) = source {
                let reduced = head.zoom_background(proxy, Some(&req.cancel));
                if reduced.is_none() && req.cancel.load(Ordering::Relaxed) {
                    return;
                }
                self.native.background = reduced;
            }
        }
        self.heads
            .retain(|(_, ds, _)| self.native.background.is_none() && *ds == scale);
    }
}

/// Background render loop: decode (cached) → proxy pass → full pass, coalescing
/// and cancelling superseded work.
pub(super) fn worker_loop(
    rx: Receiver<Request>,
    tx: Sender<Response>,
    ctx: Context,
    gate: Arc<crate::denoise_job::DenoiseGate>,
) {
    let mut caches = Caches::default();
    caches.ai.gate = gate;
    worker_loop_cached(rx, tx, ctx, caches);
}

pub(super) fn worker_loop_cached(
    rx: Receiver<Request>,
    tx: Sender<Response>,
    ctx: Context,
    mut caches: Caches,
) {
    let mut pending: Option<Request> = None;
    let mut latest: Option<Request> = None;

    loop {
        if caches.ai.poll() {
            if let Some(req) = &latest {
                let _ = tx.send(Response::status(req.generation, caches.ai.status.clone()));
                ctx.request_repaint();
                if caches.ai.plate.is_some() {
                    pending = latest.clone();
                }
            }
        }
        let mut req = match pending.take() {
            Some(r) => r,
            None => match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(r) => r,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if caches.ai.needs_head() {
                        pending = latest.clone();
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
        };
        req = newest(req, &rx);

        // One verified snapshot feeds proxy, full resolution and both overlays.
        // Re-check the store on the next edit, even with a cached RAW head.
        caches.frame = req.frame;
        let prepared = caches.ensure_decoded(req.id, &req.path).and_then(|_| {
            rpe_catalog::dcp::renderer_for(
                req.catalog.as_deref(),
                caches.decoded(),
                &req.path,
                &req.settings,
            )
            .map_err(|e| e.to_string())
        });
        let renderer = match prepared {
            Ok(renderer) => renderer,
            Err(e) => {
                latest = None;
                let _ = tx.send(Response {
                    generation: req.generation,
                    short_white: None,
                    result: Err(e),
                    render_ms: 0.0,
                    finished: true,
                    denoise: DenoiseStatus::Off,
                    status_only: false,
                });
                ctx.request_repaint();
                continue;
            }
        };

        // Keep the validated anchor with each preview so an upgrade can
        // seed Custom immediately, without reopening the RAW.
        let gains = match &renderer.dcp {
            Some(profile) => profile.short_neutral_gains(),
            None => caches.decoded().short_neutral_gains(),
        };
        let short_white = gains.map(|gains| (req.settings.profile, gains));
        let send = |result, started: Instant, finished, denoise| {
            tx.send(Response {
                generation: req.generation,
                short_white,
                result,
                render_ms: started.elapsed().as_secs_f32() * 1000.0,
                finished,
                denoise,
                status_only: false,
            })
            .is_ok()
        };
        if req.retry_ai {
            caches.ai.retry(req.download_ai);
        }
        if req.cancel_ai {
            caches.ai.cancel();
        }
        req.retry_ai = false;
        req.download_ai = None;
        req.cancel_ai = false;
        latest = Some(req.clone());

        // Target resolution: the view's explicit downsample (e.g. a zoomed-in
        // pass) when it asked for one, else the full-quality cap. The proxy is a
        // coarser pass shown first for instant feedback; when the target is
        // already that coarse (small image / zoomed way out) there's no proxy.
        caches.ai.state_for(denoise_requested(&req.settings));
        let full_ds = if denoise_requested(&req.settings) && caches.ai.plate.is_some() {
            1
        } else {
            match req.downsample {
                Some(n) => n.max(1),
                None => RenderParams::for_max_dim(caches.decoded(), PREVIEW_MAX_DIM).downsample,
            }
        };
        let proxy_ds =
            full_ds.max(RenderParams::for_max_dim(caches.decoded(), PROXY_MAX_DIM).downsample);

        let size = rpe_core::render::viewport::full_size(caches.decoded(), &req.settings);
        let target = native::target(&req, caches.decoded(), full_ds, proxy_ds);
        // Limit demosaic storage to the proxy and one refinement. The UI
        // proves recipe identity, the worker confirms the source didn't change.
        if target.is_some() {
            let scale = native::base_scale(&caches, &req, proxy_ds);
            caches.retain_native(&req, proxy_ds, scale);
        } else {
            caches.native = Default::default();
        }
        let reuse =
            target.is_some() && req.reuse_base.is_some() && req.reuse_base == caches.native.base;

        // Proxy pass: a fast, low-res render for instant feedback while dragging.
        if proxy_ds != full_ds && !reuse {
            let started = Instant::now();
            // Only a transient proxy can skip edge reconstruction. Native
            // zoom keeps this whole image for pans, scopes and sampling.
            let edge = req.settings.edge_demosaic;
            let transient = req.window.is_none() && req.settings.uses_edge_demosaic();
            if transient {
                req.settings.edge_demosaic = false;
            }
            let proxy = native::base_pass(&renderer, &mut caches, &req, proxy_ds);
            req.settings.edge_demosaic = edge;
            match proxy {
                Some(result) => {
                    caches.native.base = (result.is_ok() && !transient).then_some(req.generation);
                    let result = result.map(|output| native::Frame::Whole(output, size));
                    if !send(result, started, false, caches.ai.status.clone()) {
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
        let result = if let Some(target) = target {
            let raw = &caches.decoded.as_ref().expect("decoded ensured").2;
            caches.native.render(&renderer, raw, &req, target)
        } else {
            render_pass(&renderer, &mut caches, &req, full_ds).map(|result| {
                caches.native.base = result.is_ok().then_some(req.generation);
                result.map(|output| native::Frame::Whole(output, size))
            })
        };
        match result {
            Some(result) => {
                if !send(result, started, true, caches.ai.status.clone()) {
                    break;
                }
                ctx.request_repaint();
            }
            None => continue, // cancelled mid-render; loop back to the newer edit
        }
        if denoise_requested(&req.settings)
            && caches.ai.needs_head()
            && !req.cancel.load(Ordering::Relaxed)
        {
            let params = RenderParams::full();
            if !caches.heads.iter().any(|(_, ds, _)| *ds == 1) {
                if let Some(head) =
                    renderer.working_image(caches.decoded(), &params, Some(req.cancel.as_ref()))
                {
                    if caches.heads.len() >= 2 {
                        caches.heads.remove(0);
                    }
                    caches.heads.push((req.id, 1, head));
                }
            }
            if let Some((_, _, head)) = caches.heads.iter().find(|(_, ds, _)| *ds == 1) {
                caches
                    .ai
                    .begin(head, &caches.decoded.as_ref().expect("decoded").2.metadata);
                let _ = tx.send(Response::status(req.generation, caches.ai.status.clone()));
                ctx.request_repaint();
            }
        }
    }
}

/// Coalesce: skip ahead to the most recent queued request. A denoise Retry or
/// Cancel is carried across, since only the request after the click holds it.
pub(super) fn newest(mut req: Request, rx: &Receiver<Request>) -> Request {
    while let Ok(mut newer) = rx.try_recv() {
        if !newer.retry_ai && !newer.cancel_ai {
            newer.retry_ai = req.retry_ai;
            newer.cancel_ai = req.cancel_ai;
            newer.download_ai = req.download_ai;
        }
        req = newer;
    }
    req
}

/// Render a single pass at downsample `ds`: reuse (or build + cache) the
/// demosaic head for that resolution, then run only the settings-dependent tail.
/// Returns `None` if the request was cancelled mid-render. The decoded RAW must
/// already be cached; the `Result` carries any render error. The returned
/// `usize` echoes `ds` for the resolution sufficiency check in the UI.
pub(super) fn render_pass(
    renderer: &CpuRenderer,
    caches: &mut Caches,
    req: &Request,
    ds: usize,
) -> Option<RenderPassResult> {
    render_pass_with_ai(renderer, caches, req, ds, |ai, req, ds, head| {
        #[cfg(test)]
        if ai.is_legacy() {
            return ai.prepare(&req.settings, ds, head, || {
                req.cancel.load(Ordering::Relaxed)
            });
        }
        let _ = head;
        ai.state_for(denoise_requested(&req.settings));
        if ds == 1 && denoise_requested(&req.settings) {
            ai.plate.clone()
        } else {
            None
        }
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
    if req.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let decoded = &caches.decoded.as_ref().expect("decoded ensured").2;
    // Drop stale pixels before allocating their replacement. An AI job
    // may also take the cached 1:1 head after a reduced preview.
    caches.heads.retain(|(id, scale, head)| {
        *id == req.id
            && ((*scale != ds && !denoise_requested(&req.settings))
                || head.matches_demosaic(decoded, &req.settings))
    });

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
        let head = renderer.working_image_for_settings(
            caches.decoded(),
            &params,
            &req.settings,
            cancel,
        )?;
        // Keep only the active asset's heads, capped at the two resolutions used.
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
    let pass_status = if plate.is_none() && caches.ai.status == DenoiseStatus::Applied {
        DenoiseStatus::Pending
    } else {
        caches.ai.status.clone()
    };
    let settings = render_settings(&req.settings, &pass_status);
    let head = &mut caches.heads[head_index].2;
    renderer.set_ai_plate(head, plate);
    let decoded = &caches.decoded.as_ref().expect("decoded ensured").2;
    let (image, screen, mask_overlay) = if req.sharpen_mask {
        match renderer.render_sharpen_mask(head, decoded, &settings, cancel) {
            Some(image) => (image, None, None),
            None if req.cancel.load(Ordering::Relaxed) => return None,
            None => {
                return Some(Err(
                    "Unable to render the sharpening mask with this profile.".into(),
                ))
            }
        }
    } else {
        match screen::photo(renderer, head, decoded, &settings, None, req) {
            Ok(result) => result?,
            Err(error) => return Some(Err(error.to_string())),
        }
    };
    let hist = image.histogram(HISTOGRAM_BINS);
    Some(Ok((image, hist, ds, mask_overlay, screen)))
}
