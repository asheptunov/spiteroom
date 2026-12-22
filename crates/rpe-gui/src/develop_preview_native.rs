//! Native zoom refines just the visible part of an unchanged whole-photo base.
//! Keep scopes, geometry and thumbnails on that base, even while panning.
use super::*;
use rpe_core::render::viewport;
pub(crate) use viewport::Window;

#[derive(Debug)]
pub(super) enum Frame {
    Whole(RenderPassOutput, (usize, usize)),
    Patch(
        RenderedImage,
        Window,
        Option<Vec<u8>>,
        Option<(usize, RenderedMaskCoverage)>,
    ),
}

#[cfg(test)]
impl Frame {
    pub(super) fn whole(self) -> RenderPassOutput {
        match self {
            Frame::Whole(output, _) => output,
            Frame::Patch(..) => panic!("expected a whole preview"),
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    rendered_generation: Option<u64>,
    pub(super) short_white: Option<(rpe_core::Profile, [f32; 3])>,
    pub(super) geometry: Option<(egui::Vec2, Option<rpe_core::Crop>)>,
    base: Option<u64>,
    patch: Option<Patch>,
    sharpening_mask: bool,
}

#[path = "develop_preview_display.rs"]
mod display;
pub(crate) use display::{
    comparison_texture, owns_texture, paint, patch_for, short_gains_for, showing_sharpening_mask,
    CoveragePatch,
};

pub(crate) struct Patch {
    coverage: Option<(usize, TextureHandle)>,
    pub(crate) texture: TextureHandle,
    pub(crate) img: RenderedImage,
    window: Window,
}

impl RequestKey {
    // The displayed texture may belong to an earlier edit. Any pending
    // whole-frame render must itself cover the new zoom.
    pub(super) fn covers_zoom(&self, desired: &Self, want: usize, pending: bool) -> bool {
        self.window.is_none()
            && same_recipe(self, desired)
            && (!pending || self.downsample.is_some_and(|ds| ds <= want))
    }
}

pub(super) fn same_recipe(a: &RequestKey, b: &RequestKey) -> bool {
    a.id == b.id
        && a.catalog == b.catalog
        && a.version == b.version
        && a.path == b.path
        && a.settings == b.settings
        && a.sharpen_mask == b.sharpen_mask
        && a.mask_overlay == b.mask_overlay
}

impl View {
    fn accept_patch(
        &mut self,
        ctx: &Context,
        requested: Option<&RequestKey>,
        img: RenderedImage,
        window: Window,
        screen: Option<Vec<u8>>,
        mask: Option<(usize, RenderedMaskCoverage)>,
    ) {
        if self.base.is_none() || requested.and_then(|key| key.window) != Some(window) {
            return;
        }
        if requested.and_then(|k| k.mask_overlay) != mask.as_ref().map(|(i, _)| *i) {
            return;
        }
        self.patch = Some(Patch {
            coverage: mask.map(|(i, values)| {
                (
                    i,
                    crate::textures::overlay(
                        ctx,
                        "native-mask",
                        crate::mask_overlay_image(&values),
                    ),
                )
            }),
            texture: rgba_to_texture(
                ctx,
                "develop-native",
                [img.width, img.height],
                screen.as_deref().unwrap_or(&img.rgba),
            ),
            img,
            window,
        });
    }

    /// A pending request cannot vouch for a base it hasn't delivered. Only
    /// carry the worker generation across uninterrupted same-recipe requests.
    pub(super) fn reuse(
        &mut self,
        previous: Option<&RequestKey>,
        desired: &RequestKey,
    ) -> Option<u64> {
        if desired.window.is_none() || !previous.is_some_and(|p| same_recipe(p, desired)) {
            self.patch = None;
            self.base = None;
        }
        self.base
    }
}

pub(crate) type Visible = (Window, egui::Vec2);

pub(super) fn window(
    preview: &LivePreview,
    key: &RequestKey,
    visible: Option<Visible>,
) -> Option<Window> {
    let (bounds, full) = visible?;
    if key.downsample != Some(1)
        || key.sharpen_mask
        || key
            .mask_overlay
            .is_some_and(|i| i >= key.settings.masks.len())
        || !viewport::supports(&key.settings)
        || preview.full_size_for(key.id, key.version, &key.path) != Some(full)
        || preview.native.geometry?.1 != key.settings.crop
    {
        return None;
    }
    let previous = preview.requested.as_ref().and_then(|q| q.window);
    overscan(bounds, previous, (full.x as usize, full.y as usize))
}

/// Leave a margin on every side. A small drag then changes just the paint
/// transform, and a longer one can still reuse its whole-photo background.
fn overscan(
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

#[derive(Default)]
pub(super) struct Cache {
    head: viewport::NativeHeadCache,
    pub(super) base: Option<u64>,
    // Regrouped pixels can round differently from a direct sensor reduction.
    // Keep them isolated from the whole-image cache until leaving native zoom.
    pub(super) background: Option<(usize, WorkingImage)>,
}

impl Cache {
    pub(super) fn render(
        &mut self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        req: &Request,
        (window, params): (Window, RenderParams),
    ) -> Option<Result<Frame, String>> {
        let cancel = Some(req.cancel.as_ref());
        let head = self
            .head
            .prepare(renderer, raw, &params, &req.settings, cancel)?;
        screen::photo(renderer, head, raw, &req.settings, Some(window), req)
            .map(|frame| {
                frame.map(|(image, display, mask)| Frame::Patch(image, window, display, mask))
            })
            .map_err(|e| e.to_string())
            .transpose()
    }
}

/// Edge-aware reduction reconstructs every sensor sample even for a tiny
/// whole-photo base. Reuse a matching fit head on zoom instead of repeating
/// that work twice (first edit, then return to fit). Keep at most one such
/// head, capped at 48 MiB of camera RGB, alongside the native patch.
pub(super) fn base_scale(caches: &worker::Caches, req: &Request, proxy: usize) -> usize {
    if !req.settings.uses_edge_demosaic() {
        return proxy;
    }
    let Some((_, _, raw)) = &caches.decoded else {
        return proxy;
    };
    caches
        .heads
        .iter()
        .filter(|(id, ds, head)| {
            *id == req.id
                && *ds > 1
                && *ds <= proxy
                && head.width.saturating_mul(head.height) <= 4 * 1024 * 1024
                && head.matches_demosaic(raw, &req.settings)
        })
        .map(|(_, ds, _)| *ds)
        .max()
        .unwrap_or(proxy)
}

/// Only the zoom background may use a regrouped fit image.
pub(super) fn base_pass(
    renderer: &CpuRenderer,
    caches: &mut worker::Caches,
    req: &Request,
    proxy: usize,
) -> Option<RenderPassResult> {
    if req.window.is_some() && req.mask_overlay.is_some() {
        // Keep exact pixels for range coverage. Reuse an eligible Fit head
        // directly so edge reconstruction need not run again for the base.
        let scale = base_scale(caches, req, proxy);
        return worker::render_pass(renderer, caches, req, scale);
    }
    if let Some((scale, head)) = &caches.native.background {
        let raw = &caches.decoded.as_ref().expect("decoded ensured").2;
        return screen::photo(renderer, head, raw, &req.settings, None, req)
            .map(|frame| {
                frame.map(|(image, screen, mask)| {
                    let hist = image.histogram(HISTOGRAM_BINS);
                    (image, hist, *scale, mask, screen)
                })
            })
            .map_err(|e| e.to_string())
            .transpose();
    }
    let derived = match caches.heads.as_slice() {
        [(id, _, head)]
            if *id == req.id
                && req.window.is_some()
                && req.settings.uses_edge_demosaic()
                && viewport::supports(&req.settings)
                && !req.sharpen_mask =>
        {
            head.zoom_background(proxy, Some(&req.cancel))
        }
        _ => None,
    };
    let Some((scale, reduced)) = derived else {
        return worker::render_pass(renderer, caches, req, proxy);
    };
    caches.heads.push((req.id, scale, reduced));
    let result = worker::render_pass(renderer, caches, req, scale);
    caches.heads.retain(|(_, ds, _)| *ds != scale);
    result
}

pub(super) fn target(
    req: &Request,
    raw: &DecodedRaw,
    full_ds: usize,
    proxy_ds: usize,
) -> Option<(Window, RenderParams)> {
    let window = req.window?;
    if full_ds != 1
        || proxy_ds == 1
        || req.sharpen_mask
        || req
            .mask_overlay
            .is_some_and(|i| i >= req.settings.masks.len())
    {
        return None;
    }
    Some((window, viewport::params(raw, &req.settings, window)?))
}

/// A panic took the worker. Release the render so the app can idle; the next
/// edit or photo starts a new worker.
fn worker_stopped(preview: &mut LivePreview) {
    preview.worker = None;
    preview.in_flight = false;
    preview.cancel = None;
    preview.native = View::default();
    preview.status.error = Some("Couldn\u{2019}t render this photo.".into());
}

impl LivePreview {
    /// Drain finished renders, uploading the newest non-stale one as a texture.
    /// Both the proxy and full passes of the current generation land here; each
    /// replaces the previous texture, so the view refines proxy → full in place.
    pub(super) fn poll(&mut self, ctx: &Context) {
        let Some(w) = &self.worker else {
            return;
        };
        loop {
            let resp = match w.rx.try_recv() {
                Ok(resp) => resp,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return worker_stopped(self),
            };
            if resp.generation != self.generation {
                continue; // superseded by a newer edit
            }
            self.status.denoise = resp.denoise;
            if resp.status_only {
                continue;
            }
            self.in_flight = !resp.finished;
            self.last_render_ms = Some(resp.render_ms);
            match resp.result {
                Ok(Frame::Patch(img, window, screen, mask)) => {
                    self.native.accept_patch(
                        ctx,
                        self.requested.as_ref(),
                        img,
                        window,
                        screen,
                        mask,
                    );
                }
                Ok(Frame::Whole(
                    (img, hist, downsample, mask_overlay, screen),
                    (width, height),
                )) => {
                    self.native.patch = None;
                    self.native.rendered_generation = Some(resp.generation);
                    self.native.short_white = resp.short_white;
                    self.native.sharpening_mask =
                        self.requested.as_ref().is_some_and(|key| key.sharpen_mask);
                    // The fit worker can finish after this poll but before
                    // the next pan. Never authorize a transient proxy just
                    // because the worker has since refined that generation.
                    let transient = !resp.finished
                        && self.requested.as_ref().is_some_and(|key| {
                            key.window.is_none() && key.settings.uses_edge_demosaic()
                        });
                    self.native.base = (!transient).then_some(resp.generation);
                    // One reused texture slot (single active asset); the old
                    // handle drops when replaced, so it's intentionally not
                    // keyed per asset like the thumbnail store is.
                    self.texture = Some(rgba_to_texture(
                        ctx,
                        "develop-preview",
                        [img.width, img.height],
                        screen.as_deref().unwrap_or(&img.rgba),
                    ));
                    self.shown_rgba = Some((img.width, img.height, img.rgba));
                    self.shown_mask_overlay = mask_overlay;
                    self.shown_generation = self.shown_generation.wrapping_add(1);
                    self.histogram = Some(hist);
                    self.native.geometry = Some((
                        egui::vec2(width as f32, height as f32),
                        self.requested.as_ref().and_then(|k| k.settings.crop),
                    ));
                    self.shown_downsample = Some(downsample);
                    self.shown = self
                        .requested
                        .as_ref()
                        .map(|key| (key.id, key.version, key.path.clone()));
                    // `error` was already cleared when this request was sent.
                }
                Err(e) => {
                    // A previously available file or profile can disappear
                    // without any change to a version's saved recipe.
                    if self.shown.take().is_some() {
                        crate::ui_versions::invalidate_thumbnails(ctx);
                    }
                    self.native = View::default();
                    self.shown_downsample = None;
                    self.status.error = Some(e);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "develop_preview_native_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "develop_preview_drag_tests.rs"]
mod drag_tests;
