//! Lazy loading + caching of previews as GPU textures, keyed by asset. Previews
//! come from `rpe_core::embedded_preview` (the camera JPEG); when a file has no
//! embedded JPEG — e.g. a burst frame extracted to a mosaic-only DNG (#170) — we
//! render one from the raw sensor data via `rpe_core::render_preview` so the grid
//! still shows the photo instead of "(no preview)".
//!
//! **Thumbnails live in [`crate::thumbs`], not here.** This store's `preview()`
//! is the full-resolution single-image path (the Develop fallback and the
//! Library metadata panel): one image, on demand, so it stays synchronous
//! (#345 decision 10). The per-frame *N-item* thumbnail cost is what moved to a
//! worker pool; [`decode_thumb`] and [`downscale`] are exposed for it to call
//! off the UI thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rpe_catalog::AssetId;
use rpe_core::PreviewImage;

pub(crate) const THUMB_MAX_WIDTH: u32 = 256;

/// Longer-side cap for the render-from-raw fallback. Matches the develop view's
/// `PREVIEW_MAX_DIM` so the rendered proxy is crisp as a full preview and
/// downscales cleanly to grid thumbnails.
const RENDER_PREVIEW_MAX_DIM: usize = 1600;

#[derive(Default)]
pub struct ImageStore {
    /// `None` means we tried and there was no preview (don't retry every frame).
    previews: HashMap<AssetId, CachedTexture>,
    recent: std::collections::VecDeque<AssetId>,
}

#[derive(Clone)]
struct CachedTexture {
    path: PathBuf,
    handle: Option<TextureHandle>,
}

impl ImageStore {
    /// Get (loading once) the full-resolution preview texture for an asset.
    pub fn preview(&mut self, ctx: &Context, id: AssetId, path: &Path) -> Option<TextureHandle> {
        // Develop owns its settled render separately. Limit transient camera
        // previews to the current photo and two neighbours during key repeat.
        self.recent.retain(|&old| old != id);
        self.recent.push_back(id);
        if self.recent.len() > 3 {
            if let Some(old) = self.recent.pop_front() {
                self.previews.remove(&old);
            }
        }
        if let Some(slot) = self.previews.get(&id) {
            if slot.path == path {
                return slot.handle.clone();
            }
        }
        let handle = decode_thumb(path, 0).map(|p| {
            let longest = p.width.max(p.height);
            let preview = if longest > 2048 {
                downscale(&p, ((p.width as u64 * 2048) / longest as u64).max(1) as u32)
            } else {
                p
            };
            upload(ctx, &format!("preview-{id}"), &preview)
        });
        self.previews.insert(
            id,
            CachedTexture {
                path: path.to_path_buf(),
                handle: handle.clone(),
            },
        );
        handle
    }

    /// Drop cached preview textures (e.g. after the catalog reloads).
    pub fn clear(&mut self) {
        self.previews.clear();
        self.recent.clear();
    }
}

/// Decode `path`'s preview image: the embedded camera JPEG, falling back to a
/// render from the raw sensor data. **Pure and `Context`-free**, so the
/// thumbnail pool can call it on a worker thread ([`crate::thumbs`]); nothing
/// here touches egui or the GPU.
///
/// The embedded JPEG belongs to a roll file's first frame, so later frames are
/// always rendered from their own sensor data.
pub(crate) fn decode_thumb(path: &Path, frame: u32) -> Option<PreviewImage> {
    if frame != 0 {
        return render_from_raw(path, frame);
    }
    match rpe_core::embedded_preview(path) {
        Ok(Some(p)) => Some(p),
        // No embedded JPEG (e.g. a burst frame extracted to a mosaic-only DNG):
        // render a proxy from the raw sensor data rather than show "(no preview)".
        Ok(None) => render_from_raw(path, frame),
        Err(e) => {
            crate::logging::log(
                crate::logging::Level::Warn,
                format!("embedded preview failed for {}: {e}", path.display()),
            );
            render_from_raw(path, frame)
        }
    }
}

fn render_from_raw(path: &Path, frame: u32) -> Option<PreviewImage> {
    match rpe_core::render_preview_frame(path, frame as usize, RENDER_PREVIEW_MAX_DIM) {
        Ok(p) => Some(p),
        Err(e) => {
            crate::logging::log(
                crate::logging::Level::Warn,
                format!("preview render failed for {}: {e}", path.display()),
            );
            None
        }
    }
}

fn upload(ctx: &Context, name: &str, img: &PreviewImage) -> TextureHandle {
    rgba_to_texture(
        ctx,
        name,
        [img.width as usize, img.height as usize],
        &img.rgba,
    )
}

/// Upload a tightly-packed RGBA8 buffer as a GPU texture (linear filtering).
/// Shared by the thumbnail/preview store and the live develop preview.
pub fn rgba_to_texture(ctx: &Context, name: &str, size: [usize; 2], rgba: &[u8]) -> TextureHandle {
    let image = bounded(size, ctx.input(|i| i.max_texture_side), |i| {
        let p = &rgba[4 * i..4 * i + 4];
        egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])
    })
    .unwrap_or_else(|| ColorImage::from_rgba_unmultiplied(size, rgba));
    ctx.load_texture(name, image, TextureOptions::LINEAR)
}

pub(crate) fn overlay(ctx: &Context, name: &str, image: ColorImage) -> TextureHandle {
    let image = bounded(image.size, ctx.input(|i| i.max_texture_side), |i| {
        image.pixels[i]
    })
    .unwrap_or(image);
    ctx.load_texture(name, image, TextureOptions::LINEAR)
}

// Sample the display proxy only. The render and export buffers stay full resolution.
fn bounded(
    [w, h]: [usize; 2],
    limit: usize,
    pixel: impl Fn(usize) -> egui::Color32,
) -> Option<ColorImage> {
    let longest = w.max(h);
    if longest <= limit || w == 0 || h == 0 {
        return None;
    }
    let scale = |n: usize| ((n * limit + longest / 2) / longest).max(1);
    let (dw, dh) = (scale(w), scale(h));
    let mut pixels = Vec::with_capacity(dw * dh);
    for y in 0..dh {
        let row = (2 * y + 1) * h / (2 * dh) * w;
        for x in 0..dw {
            pixels.push(pixel(row + (2 * x + 1) * w / (2 * dw)));
        }
    }
    Some(ColorImage::new([dw, dh], pixels))
}

/// Box-average downscale to at most `max_width` (keeps aspect). Cheap and good
/// enough for grid thumbnails. Called on a decode worker, never the UI thread.
pub(crate) fn downscale(src: &PreviewImage, max_width: u32) -> PreviewImage {
    if src.width <= max_width {
        return src.clone();
    }
    let scale = src.width as f32 / max_width as f32;
    let dst_w = max_width;
    let dst_h = ((src.height as f32) / scale).round().max(1.0) as u32;
    let mut rgba = vec![0u8; (dst_w * dst_h * 4) as usize];

    for y in 0..dst_h {
        let sy = (y as f32 * scale) as u32;
        for x in 0..dst_w {
            let sx = (x as f32 * scale) as u32;
            let si = ((sy * src.width + sx) * 4) as usize;
            let di = ((y * dst_w + x) * 4) as usize;
            rgba[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
        }
    }
    PreviewImage {
        width: dst_w,
        height: dst_h,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_preview_and_overlay_fit_both_gpu_axes() {
        for size in [[8640, 1], [1, 8640]] {
            let img = bounded(size, 8192, |i| {
                assert!(i < 8640);
                egui::Color32::WHITE
            })
            .unwrap();
            assert_eq!(img.pixels.len(), 8192);
            assert!(img.size.iter().all(|n| *n <= 8192));
        }
        assert!(bounded([8192, 512], 8192, |_| unreachable!()).is_none());
    }
    #[test]
    fn asset_preview_negative_cache_is_path_sensitive() {
        let ctx = Context::default();
        let id = 7;
        let old_path = Path::new("/missing/old.arw");
        let new_path = Path::new("/missing/new.arw");
        let mut images = ImageStore::default();

        assert!(images.preview(&ctx, id, old_path).is_none());
        assert_eq!(images.previews.get(&id).unwrap().path, old_path);

        assert!(images.preview(&ctx, id, new_path).is_none());
        assert_eq!(images.previews.get(&id).unwrap().path, new_path);
    }
}

#[test]
fn browsing_cannot_keep_all_previous_camera_previews() {
    let mut images = ImageStore::default();
    let ctx = Context::default();
    for id in 1..32 {
        images.preview(&ctx, id, Path::new("missing.ARW"));
    }
    assert_eq!(images.previews.len(), 3);
    assert!(images.previews.contains_key(&31));
}
