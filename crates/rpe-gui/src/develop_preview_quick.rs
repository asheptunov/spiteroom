//! What Develop shows while Recover fine detail is still working.
//!
//! It reconstructs every sensor sample, even for a small preview, which takes
//! seconds on a large RAW. Standard reconstruction fills in until it is done.
use super::*;

/// Smaller sensors finish quickly enough to go straight to the final picture.
const LARGE: usize = 4_000_000;

/// One unfinished picture to show before the final one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stage {
    pub(super) scale: usize,
    /// Use standard reconstruction even though the edit recovers fine detail.
    pub(super) plain: bool,
    /// The final whole photo replaces it, so nothing may rely on its pixels.
    pub(super) transient: bool,
}

/// Whether fine detail for this edit still needs a slow pass over the sensor,
/// with no finished head between `scales` to reuse.
fn slow(caches: &worker::Caches, req: &Request, scales: std::ops::RangeInclusive<usize>) -> bool {
    let Some((_, _, raw)) = &caches.decoded else {
        return false;
    };
    raw.samples.len() >= caches.quick_from.unwrap_or(LARGE)
        && !caches.heads.iter().any(|(id, scale, head)| {
            *id == req.id && scales.contains(scale) && head.matches_demosaic(raw, &req.settings)
        })
}

/// The pictures to show first, given the scale of the fast proxy and of the
/// final whole photo. `window` is set when the final picture is a 1:1 window.
pub(super) fn stages(
    caches: &worker::Caches,
    req: &Request,
    proxy: usize,
    full: usize,
    window: bool,
) -> Vec<Stage> {
    let edge = req.settings.uses_edge_demosaic();
    let transient = edge && req.window.is_none();
    let mut stages = Vec::new();
    // Once the pointer stops, go directly to a cached Fit refinement.
    // A native patch still needs its newly edited whole-photo background.
    if req.motion == motion::Phase::Release
        && !window
        && full > 1
        && caches.decoded.as_ref().is_some_and(|(_, _, raw)| {
            caches.heads.iter().any(|(id, ds, head)| {
                *id == req.id
                    && *ds == full
                    && head.width * head.height <= 4 * 1024 * 1024
                    && head.matches_demosaic(raw, &req.settings)
            })
        })
    {
        return stages;
    }
    if proxy != full {
        // A 1:1 view keeps this picture around its window. Range masks read
        // its pixels, so their overlay waits for the exact ones.
        let base = edge
            && window
            && req.mask_overlay.is_none()
            && caches.native.background.is_none()
            && slow(caches, req, 2..=proxy);
        stages.push(Stage {
            scale: proxy,
            plain: transient || base,
            transient,
        });
    }
    if transient && full > 1 && !denoise_requested(&req.settings) && slow(caches, req, full..=full)
    {
        stages.push(Stage {
            scale: full,
            plain: true,
            transient,
        });
    }
    stages
}

#[cfg(test)]
#[path = "develop_preview_quick_tests.rs"]
mod tests;
