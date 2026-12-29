//! While a V2 slider moves, let one cheap picture finish. The view supplies
//! the newest edit on every repaint, so intermediate values need no queue.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Still,
    Drag,
    Release,
    /// Nothing to show. The view got smaller, so get ready for its next edit.
    Prepare,
}

const DRAG_MAX_DIM: usize = 480;

/// Only adjustments within the same view can wait for an older picture.
/// Screen changes invalidate the request separately, before the next poll.
fn same_view(a: &RequestKey, b: &RequestKey) -> bool {
    a.id == b.id
        && a.frame == b.frame
        && a.version == b.version
        && a.path == b.path
        && a.catalog == b.catalog
        && a.downsample == b.downsample
        && a.window == b.window
        && a.sharpen_mask == b.sharpen_mask
        && a.mask_overlay == b.mask_overlay
        && a.settings.crop == b.settings.crop
        && a.settings.orientation == b.settings.orientation
        && a.settings.profile == b.settings.profile
        && a.settings.creative_look == b.settings.creative_look
        && a.settings.process_version == b.settings.process_version
        && a.settings.v2_minor == b.settings.v2_minor
        && a.settings.edge_demosaic == b.settings.edge_demosaic
        && a.settings.ai_denoise == b.settings.ai_denoise
        && a.settings.masks == b.settings.masks
}

pub(super) fn submit(
    preview: &mut LivePreview,
    ctx: &Context,
    desired: RequestKey,
    dragging: bool,
) {
    let compatible = (dragging || preview.status.dragging)
        && desired.settings.process_version == rpe_core::ProcessVersion::V2
        && !denoise_requested(&desired.settings)
        && !desired.sharpen_mask
        && desired.mask_overlay.is_none()
        && preview.status.pending.is_none()
        && preview
            .requested
            .as_ref()
            .is_some_and(|old| same_view(old, &desired));
    let motion = if compatible && dragging {
        if preview.status.dragging {
            preview.poll(ctx);
            if preview.in_flight || preview.requested.as_ref() == Some(&desired) {
                return;
            }
        }
        Phase::Drag
    } else if compatible && preview.status.dragging {
        // Even if the value is unchanged, the drag image was temporary.
        Phase::Release
    } else {
        Phase::Still
    };
    recovery::submit(preview, ctx, desired, motion);
}

pub(super) fn drag_scale(raw: &DecodedRaw, proxy: usize) -> usize {
    RenderParams::for_max_dim(raw, DRAG_MAX_DIM)
        .downsample
        .max(proxy.saturating_add(1))
}

/// Borrow the ordinary proxy slot while moving, preserving the exact Fit
/// head or native background and patch. A distinct scale keeps the temporary
/// head out of the normal pass even when the whole photo is very small.
pub(super) fn render(
    ctx: &Context,
    renderer: &CpuRenderer,
    caches: &mut worker::Caches,
    req: &mut Request,
    full: usize,
    proxy: usize,
) -> Option<RenderPassResult> {
    let keep = if req.window.is_some() {
        native::base_scale(caches, req, proxy)
    } else {
        full
    };
    let raw = &caches.decoded.as_ref().expect("decoded ensured").2;
    let scale = drag_scale(raw, proxy);
    caches
        .heads
        .retain(|(_, ds, _)| *ds == keep || *ds == scale);
    caches.drag_scale = Some(scale);
    caches.native.base = None;
    req.settings.edge_demosaic = false;
    if let Some(image) = caches.gpu.drag(ctx, req, raw, scale) {
        let hist = image.histogram(HISTOGRAM_BINS);
        return Some(Ok((image, hist, scale, None, None)));
    }
    worker::render_pass(renderer, caches, req, scale)
}

#[cfg(test)]
#[path = "develop_preview_motion_tests.rs"]
mod tests;
