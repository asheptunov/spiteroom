//! Lazy loading + caching of previews as GPU textures, keyed by asset. Previews
//! come from `rpe_core::embedded_preview` (the camera JPEG); when a file has no
//! embedded JPEG — e.g. a burst frame extracted to a mosaic-only DNG (#170) — we
//! render one from the raw sensor data via `rpe_core::render_preview` so the grid
//! still shows the photo instead of "(no preview)". Thumbnails are CPU-downscaled
//! copies so the grid stays light on VRAM.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rpe_catalog::AssetId;
use rpe_core::PreviewImage;

const THUMB_MAX_WIDTH: u32 = 256;

/// Longer-side cap for the render-from-raw fallback. Matches the develop view's
/// `PREVIEW_MAX_DIM` so the rendered proxy is crisp as a full preview and
/// downscales cleanly to grid thumbnails.
const RENDER_PREVIEW_MAX_DIM: usize = 1600;

#[derive(Default)]
pub struct ImageStore {
    /// `None` means we tried and there was no preview (don't retry every frame).
    thumbs: HashMap<AssetId, CachedTexture>,
    previews: HashMap<AssetId, CachedTexture>,
    /// Thumbs for files not (yet) in the catalog — the import dialog's grid —
    /// keyed by path since there's no asset id before import.
    path_thumbs: HashMap<PathBuf, Option<TextureHandle>>,
}

#[derive(Clone)]
struct CachedTexture {
    path: PathBuf,
    handle: Option<TextureHandle>,
}

impl ImageStore {
    /// Whether an asset thumbnail has already been attempted for this path.
    /// Negative results count as cached so an unavailable preview is not
    /// retried on every frame.
    pub fn thumb_cached(&self, id: AssetId, path: &Path) -> bool {
        self.thumbs.get(&id).is_some_and(|slot| slot.path == path)
    }

    /// Get (loading once) a downscaled thumbnail texture for an asset.
    pub fn thumb(&mut self, ctx: &Context, id: AssetId, path: &Path) -> Option<TextureHandle> {
        if let Some(slot) = self.thumbs.get(&id) {
            if slot.path == path {
                return slot.handle.clone();
            }
        }
        let handle = load_preview(path)
            .map(|p| downscale(&p, THUMB_MAX_WIDTH))
            .map(|p| upload(ctx, &format!("thumb-{id}"), &p));
        self.thumbs.insert(
            id,
            CachedTexture {
                path: path.to_path_buf(),
                handle: handle.clone(),
            },
        );
        handle
    }

    /// Get (loading once) the full-resolution preview texture for an asset.
    pub fn preview(&mut self, ctx: &Context, id: AssetId, path: &Path) -> Option<TextureHandle> {
        if let Some(slot) = self.previews.get(&id) {
            if slot.path == path {
                return slot.handle.clone();
            }
        }
        let handle = load_preview(path).map(|p| upload(ctx, &format!("preview-{id}"), &p));
        self.previews.insert(
            id,
            CachedTexture {
                path: path.to_path_buf(),
                handle: handle.clone(),
            },
        );
        handle
    }

    /// Whether a path-keyed thumb load has already been attempted. Lets the
    /// import grid budget fresh decodes per frame instead of stalling one
    /// frame on hundreds of embedded JPEGs.
    pub fn path_thumb_cached(&self, path: &Path) -> bool {
        self.path_thumbs.contains_key(path)
    }

    /// Get (loading once) a downscaled thumbnail for a not-yet-imported file.
    pub fn path_thumb(&mut self, ctx: &Context, path: &Path) -> Option<TextureHandle> {
        if let Some(slot) = self.path_thumbs.get(path) {
            return slot.clone();
        }
        let handle = load_preview(path)
            .map(|p| downscale(&p, THUMB_MAX_WIDTH))
            .map(|p| upload(ctx, &format!("ithumb-{}", path.display()), &p));
        self.path_thumbs.insert(path.to_path_buf(), handle.clone());
        handle
    }

    /// Drop cached textures (e.g. after the catalog reloads).
    pub fn clear(&mut self) {
        self.thumbs.clear();
        self.previews.clear();
        self.path_thumbs.clear();
    }
}

fn load_preview(path: &Path) -> Option<PreviewImage> {
    match rpe_core::embedded_preview(path) {
        Ok(Some(p)) => Some(p),
        // No embedded JPEG (e.g. a burst frame extracted to a mosaic-only DNG):
        // render a proxy from the raw sensor data rather than show "(no preview)".
        Ok(None) => render_from_raw(path),
        Err(e) => {
            crate::logging::log_line(format!(
                "embedded preview failed for {}: {e}",
                path.display()
            ));
            render_from_raw(path)
        }
    }
}

fn render_from_raw(path: &Path) -> Option<PreviewImage> {
    match rpe_core::render_preview(path, RENDER_PREVIEW_MAX_DIM) {
        Ok(p) => Some(p),
        Err(e) => {
            crate::logging::log_line(format!("preview render failed for {}: {e}", path.display()));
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
    let color = ColorImage::from_rgba_unmultiplied(size, rgba);
    ctx.load_texture(name, color, TextureOptions::LINEAR)
}

/// Box-average downscale to at most `max_width` (keeps aspect). Cheap and good
/// enough for grid thumbnails.
fn downscale(src: &PreviewImage, max_width: u32) -> PreviewImage {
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
    fn asset_thumb_negative_cache_is_path_sensitive() {
        let ctx = Context::default();
        let id = 7;
        let old_path = Path::new("/missing/old.arw");
        let new_path = Path::new("/missing/new.arw");
        let mut images = ImageStore::default();

        assert!(!images.thumb_cached(id, old_path));
        assert!(images.thumb(&ctx, id, old_path).is_none());
        assert!(images.thumb_cached(id, old_path));
        assert_eq!(images.thumbs.get(&id).unwrap().path, old_path);

        assert!(!images.thumb_cached(id, new_path));
        assert!(images.thumb(&ctx, id, new_path).is_none());
        assert!(images.thumb_cached(id, new_path));
        assert_eq!(images.thumbs.get(&id).unwrap().path, new_path);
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
