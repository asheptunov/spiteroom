//! Keep two completed, unconverted windows from one whole-photo generation.
//! The UI only offers reuse for the same recipe. The worker also checks the
//! base generation, which changes on source replacement or a fresh render.
use super::*;

#[derive(Default)]
pub(super) struct Recent {
    current: Option<(Window, RenderedImage)>,
    previous: Option<(Window, RenderedImage)>,
    base: Option<u64>,
}

impl LivePreview {
    // Finish a useful nearby refinement instead of starving the display on
    // continuous drags. The next repaint samples the latest viewport.
    pub(in crate::develop_preview) fn wait_for_pan(&self, desired: &RequestKey) -> bool {
        !self.status.dragging
            && self.in_flight
            && self.status.pending.is_none()
            && self.native.patch.is_some()
            && self.requested.as_ref().is_some_and(|old| {
                same_recipe(old, desired)
                    && old
                        .window
                        .zip(desired.window)
                        .is_some_and(|((x, y, w, h), (u, v, a, b))| {
                            (w, h) == (a, b) && x.abs_diff(u) < w / 2 && y.abs_diff(v) < h / 2
                        })
            })
    }
}

impl Cache {
    pub(in crate::develop_preview) fn refine(
        &mut self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        req: &Request,
        target: (Window, RenderParams),
    ) -> Option<Result<Frame, String>> {
        let (window, _) = target;
        let (_, _, width, height) = window;
        // At most 48 MiB of RGBA per retained window.
        let active = width.saturating_mul(height) <= 12 * 1024 * 1024
            && req.screen.is_none()
            && req.mask_overlay.is_none()
            && req.settings.masks.is_empty()
            && req.settings.crop.is_none()
            && self.base.is_some();
        if !active || self.base != req.reuse_base || self.base != self.recent.base {
            self.recent = Recent::default();
        }
        if !active {
            return self.render(renderer, raw, req, target);
        }
        let result = self.reuse_pixels(renderer, raw, req, target);
        if let Some(Ok(Frame::Patch(image, _, _, _))) = &result {
            self.recent.base = self.base;
            self.recent.previous = self.recent.current.replace((window, image.clone()));
        }
        result
    }

    fn reuse_pixels(
        &mut self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        req: &Request,
        target: (Window, RenderParams),
    ) -> Option<Result<Frame, String>> {
        let (window, _) = target;
        let (x, y, width, height) = window;
        if let Some((_, image)) = self
            .recent
            .previous
            .as_ref()
            .filter(|(old, _)| *old == window)
        {
            return Some(Ok(Frame::Patch(image.clone(), window, None, None)));
        }
        let Some((prior, image)) = self.recent.current.as_ref() else {
            return self.render(renderer, raw, req, target);
        };
        let (u, v, a, b) = *prior;
        let left = u.max(x);
        let right = (u + a).min(x + width);
        let top = v.max(y);
        let bottom = (v + b).min(y + height);
        if left >= right || top >= bottom || (right - left) * (bottom - top) < width * height / 2 {
            return self.render(renderer, raw, req, target);
        }
        let mut merged = RenderedImage {
            width,
            height,
            rgba: vec![0; width * height * 4],
        };
        for j in top..bottom {
            if req.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let from = ((j - v) * a + left - u) * 4;
            let to = ((j - y) * width + left - x) * 4;
            let size = (right - left) * 4;
            merged.rgba[to..to + size].copy_from_slice(&image.rgba[from..from + size]);
        }
        let bands = [
            (x, y, width, top - y),
            (x, bottom, width, y + height - bottom),
            (x, top, left - x, bottom - top),
            (right, top, x + width - right, bottom - top),
        ];
        for strip in bands.into_iter().filter(|s| s.2 > 0 && s.3 > 0) {
            let Some(params) = viewport::params(raw, &req.settings, strip) else {
                return self.render(renderer, raw, req, target);
            };
            match self.render(renderer, raw, req, (strip, params))? {
                Ok(Frame::Patch(piece, _, _, _)) => {
                    for j in 0..piece.height {
                        let a = j * piece.width * 4;
                        let b = ((strip.1 - y + j) * width + strip.0 - x) * 4;
                        merged.rgba[b..b + 4 * piece.width]
                            .copy_from_slice(&piece.rgba[a..a + 4 * piece.width]);
                    }
                }
                other => return Some(other),
            }
        }
        Some(Ok(Frame::Patch(merged, window, None, None)))
    }
}

/// Leave a margin on every side. A small drag then changes just the paint
/// transform, and a longer one can still reuse its whole-photo background.
pub(super) fn overscan(
    (x, y, w, h): Window,
    previous: Option<Window>,
    (width, height): (usize, usize),
) -> Option<Window> {
    let right = x.checked_add(w)?;
    let bottom = y.checked_add(h)?;
    if w == 0 || h == 0 || right > width || bottom > height {
        return None;
    }
    if let Some((u, v, a, b)) = previous {
        if u <= x
            && v <= y
            && u + a >= right
            && v + b >= bottom
            && u + a <= width
            && v + b <= height
        {
            return previous;
        }
    }
    const PAD: usize = 128;
    let left = x.saturating_sub(PAD);
    let top = y.saturating_sub(PAD);
    let w = (right + PAD).min(width) - left;
    let h = (bottom + PAD).min(height) - top;
    (w != width || h != height).then_some((left, top, w, h))
}
