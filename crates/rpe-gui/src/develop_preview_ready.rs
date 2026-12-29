//! Prepare the exact Fit size before an edit needs it.
//!
//! A photo that is already sharper than the view stays on screen when the view
//! shrinks, for instance on a smaller display. Without this, the first slider
//! release would have to reconstruct the photo at the new size.
use super::*;
use std::sync::mpsc::TrySendError;

/// The photo on screen covers `desired`. Tell the worker about its new size.
pub(super) fn request(preview: &mut LivePreview, ctx: &Context, desired: RequestKey) {
    let changed = preview.requested.as_ref().is_some_and(|old| {
        old.window.is_none() && desired.window.is_none() && old.downsample != desired.downsample
    });
    if !changed || preview.in_flight || denoise_requested(&desired.settings) {
        return;
    }
    let Some(worker) = &preview.worker else {
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    // The photo doesn't change, so its generation doesn't either.
    let req = Request {
        motion: motion::Phase::Prepare,
        ticket: None,
        window: None,
        reuse_base: None,
        screen: preview.status.screen.clone(),
        catalog: desired.catalog.clone(),
        generation: preview.generation,
        id: desired.id,
        version: desired.version,
        path: desired.path.clone(),
        frame: desired.frame,
        settings: desired.settings.clone(),
        downsample: desired.downsample,
        sharpen_mask: desired.sharpen_mask,
        mask_overlay: desired.mask_overlay,
        cancel: cancel.clone(),
        action: None,
    };
    match worker.tx.try_send(req) {
        Ok(()) => {
            if let Some(old) = preview.cancel.replace(cancel) {
                old.store(true, Ordering::Relaxed);
            }
            preview.requested = Some(desired);
        }
        Err(TrySendError::Full(_)) => ctx.request_repaint(),
        // The next edit reports a stopped worker.
        Err(TrySendError::Disconnected(_)) => {}
    }
}

/// Requests have paused. Wait until now so resizing the window prepares only
/// the size it ends at.
pub(super) fn idle(ctx: &Context, caches: &mut worker::Caches, latest: &mut Option<Request>) {
    let Some(req) = latest else { return };
    if req.motion == motion::Phase::Prepare {
        build(caches, req);
        req.motion = motion::Phase::Still;
    }
    caches.gpu.idle(ctx, req, &caches.decoded);
}

/// Build the head for the size in `req` unless it is cached. This never sends
/// a picture or an error: an edit repeats every check and reports problems.
fn build(caches: &mut worker::Caches, req: &Request) {
    let Some(scale) = req.downsample.filter(|ds| *ds > 1) else {
        return;
    };
    let Some((id, path, raw)) = &caches.decoded else {
        return;
    };
    if *id != req.id || *path != req.path || caches.frame != req.frame {
        return;
    }
    let proxy = scale.max(RenderParams::for_max_dim(raw, PROXY_MAX_DIM).downsample);
    caches.gpu.schedule(proxy);
    let current = |(id, ds, head): &(AssetId, usize, WorkingImage)| {
        *id == req.id && *ds == scale && head.matches_demosaic(raw, &req.settings)
    };
    if caches.heads.iter().any(current) {
        return;
    }
    let Ok(renderer) =
        rpe_catalog::dcp::renderer_for(req.catalog.as_deref(), raw, &req.path, &req.settings)
    else {
        return;
    };
    let params = RenderParams {
        downsample: scale,
        ..Default::default()
    };
    let Some(head) =
        renderer.working_image_for_settings(raw, &params, &req.settings, Some(&req.cancel))
    else {
        return; // an edit arrived first
    };
    caches.heads.retain(|(_, ds, _)| *ds != scale);
    if caches.heads.len() >= 2 {
        caches.heads.remove(0);
    }
    caches.heads.push((req.id, scale, head));
}

#[cfg(test)]
#[path = "develop_preview_ready_tests.rs"]
mod tests;
