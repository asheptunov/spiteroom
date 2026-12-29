//! Cached rendering and proxy/full delivery for the Develop worker.
use super::recovery::{newest, sync_ticket};
use super::*;
use crate::denoise_preview::{render_settings, DenoiseCache};

#[path = "develop_preview_ai_proxy.rs"]
mod ai_proxy;

/// Per-asset worker caches: the decoded RAW (decode is the costly one-time step)
/// and up to two demosaic heads — the proxy- and full-resolution
/// [`WorkingImage`]s — reused across edits so a slider drag only re-runs the
/// cheap tail. Keys include resolution, padded region and demosaic mode.
#[derive(Default)]
pub(super) struct Caches {
    pub(super) reduced: Option<ai_proxy::Reduced>,
    pub(super) native: native::Cache,
    pub(super) decoded: Option<(AssetId, PathBuf, Arc<DecodedRaw>)>,
    pub(super) heads: Vec<(AssetId, usize, WorkingImage)>,
    pub(super) gpu: gpu::Preview,
    pub(super) drag_scale: Option<usize>,
    /// Sensor size that gets quick pictures first, when a test sets its own.
    pub(super) quick_from: Option<usize>,
    pub(super) ai: DenoiseCache,
    pub(super) source_stamp: Option<(u64, Option<std::time::SystemTime>)>,
    /// Roll frame to decode for the asset being prepared.
    pub(super) frame: u32,
    pub(super) version: Option<DevelopVersionId>,
    pub(super) catalog: Option<PathBuf>,
}

impl Caches {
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
    comparison: bool,
) {
    let mut caches = Caches::default();
    caches.ai.gate = gate;
    caches.gpu.comparison = comparison;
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

    'requests: loop {
        let changed = match latest.as_ref().and_then(|r| r.ticket.as_ref()) {
            Some(ticket) => sync_ticket(&mut caches, ticket),
            None => caches.ai.poll(),
        };
        if changed {
            if let Some(req) = &latest {
                let _ = tx.send(Response::status(req.generation, caches.ai.status.clone()));
                ctx.request_repaint();
                // Never replace an edit already dequeued after the proxy pass.
                if pending.is_none() && caches.ai.plate.is_some() {
                    pending = latest.clone();
                }
            }
        }
        let mut req = match pending.take() {
            Some(r) => r,
            None => match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(r) => r,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ready::idle(&ctx, &mut caches, &mut latest);
                    if latest.as_ref().is_some_and(|r| r.ticket.is_none()) && caches.ai.needs_head()
                    {
                        pending = latest.clone();
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
        };
        req = newest(req, &rx);
        if req.motion == motion::Phase::Prepare {
            latest = Some(req);
            continue;
        }
        if latest.as_ref().is_some_and(|r| r.ticket.is_some()) {
            // The queue owns retention. Avoid a second Recent cache here.
            caches.ai.plate = None;
            caches.ai.status = DenoiseStatus::Off;
        }

        let Some(renderer) = recovery::prepare(&mut caches, &req, &tx) else {
            latest = None;
            ctx.request_repaint();
            continue;
        };

        // Keep the validated anchor with each preview so an upgrade can
        // seed Custom immediately, without reopening the RAW.
        let gains = match &renderer.dcp {
            Some(profile) => profile.short_neutral_gains(),
            None => caches.decoded().short_neutral_gains(),
        };
        let short_white = gains.map(|gains| (req.settings.profile, gains));
        let generation = req.generation;
        let send = |result, started: Instant, finished, denoise| {
            tx.send(Response {
                generation,
                short_white,
                result,
                render_ms: started.elapsed().as_secs_f32() * 1000.0,
                finished,
                denoise,
                status_only: false,
            })
            .is_ok()
        };
        if req.ticket.is_some() {
            req.action = None;
        }
        match req.action.take() {
            Some(DenoiseAction::Retry(download)) => caches.ai.retry(download),
            Some(DenoiseAction::Cancel) => caches.ai.cancel(),
            None => {}
        }
        latest = Some(req.clone());

        // Target resolution: the view's explicit downsample (e.g. a zoomed-in
        // pass) when it asked for one, else the full-quality cap. The proxy is a
        // coarser pass shown first for instant feedback; when the target is
        // already that coarse (small image / zoomed way out) there's no proxy.
        let lens = caches.decoded().corrects_lens(&req.settings);
        if denoise_requested(&req.settings) {
            caches
                .ai
                .match_input(lens, req.settings.ai_denoise.detailed_input());
        }
        if let Some(ticket) = &req.ticket {
            sync_ticket(&mut caches, ticket);
        }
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
        if req.motion == motion::Phase::Drag {
            let started = Instant::now();
            if let Some(frame) =
                motion::render(&ctx, &renderer, &mut caches, &mut req, full_ds, proxy_ds)
            {
                let result = frame.map(|output| native::Frame::Whole(output, size));
                if !send(result, started, true, DenoiseStatus::Off) {
                    return;
                }
                ctx.request_repaint();
            }
            continue;
        }
        if let Some(scale) = caches.drag_scale.take() {
            caches.heads.retain(|(_, ds, _)| *ds != scale);
        }
        caches.gpu.schedule(proxy_ds);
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

        // Unfinished pictures for instant feedback: a fast, low-res proxy while
        // dragging, then a standard one while fine detail is recovered.
        let stages = if reuse {
            Vec::new()
        } else {
            quick::stages(&caches, &req, proxy_ds, full_ds, target.is_some())
        };
        for stage in stages {
            let started = Instant::now();
            let edge = req.settings.edge_demosaic;
            req.settings.edge_demosaic = edge && !stage.plain;
            let proxy = ai_proxy::render(&renderer, &mut caches, &req, stage.scale);
            req.settings.edge_demosaic = edge;
            match proxy {
                Some(result) => {
                    caches.native.base =
                        (result.is_ok() && !stage.transient).then_some(req.generation);
                    let result = result.map(|output| native::Frame::Whole(output, size));
                    if !send(result, started, false, caches.ai.status.clone()) {
                        return;
                    }
                    ctx.request_repaint();
                }
                None if req.cancel.load(Ordering::Relaxed) => continue 'requests,
                None => {} // No compatible proxy. Continue to full resolution.
            }

            // If a newer edit already arrived, stay responsive: skip the full
            // pass and go straight to it instead of refining stale pixels.
            match rx.try_recv() {
                Ok(newer) => {
                    pending = Some(newer);
                    continue 'requests;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return,
            }
        }

        // Full pass: the settled, full-quality render (or the only pass when the
        // target was already coarse enough that no proxy was worthwhile).
        let started = Instant::now();
        let result = if let Some(target) = target {
            let raw = &caches.decoded.as_ref().expect("decoded ensured").2;
            caches.native.refine(&renderer, raw, &req, target)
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
        if req.ticket.is_none() {
            recovery::start_local(&mut caches, &req, &renderer, lens, &tx, &ctx);
        }
    }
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
    let fallback;
    let source = if denoise_requested(&req.settings) && (ds != 1 || caches.ai.plate.is_none()) {
        fallback = render_settings(&req.settings, &DenoiseStatus::Pending);
        &fallback
    } else {
        &req.settings
    };
    // Drop stale pixels before allocating their replacement. An AI job
    // may also take the cached 1:1 head after a reduced preview.
    caches.heads.retain(|(id, scale, head)| {
        *id == req.id
            && ((*scale != ds && !denoise_requested(&req.settings))
                || head.matches_demosaic(decoded, source))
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
        let head =
            renderer.working_image_for_settings(caches.decoded(), &params, source, cancel)?;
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
    if !renderer.set_ai_plate(head, plate) {
        renderer.set_ai_plate(head, None);
        return Some(Err(
            "The denoise result does not match this preview size.".into()
        ));
    }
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
