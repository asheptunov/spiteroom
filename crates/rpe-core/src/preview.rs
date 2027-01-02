//! Embedded preview extraction. RAW files carry a camera-rendered JPEG; pulling
//! it is far cheaper than decoding + demosaicing the sensor, so it's how we show
//! real images before the full render pipeline exists.
//!
//! Returns a plain RGBA8 buffer ([`PreviewImage`]) so views don't depend on the
//! `image` crate or `rawler` directly.
//!
//! The embedded JPEG is stored in the sensor's native orientation with a
//! separate EXIF Orientation tag (the camera never rotates the pixels), and
//! `image`'s JPEG loader ignores that tag — so the raw preview comes back
//! unrotated. We apply the RAW's EXIF orientation here, the same one the render
//! pipeline applies to the demosaiced sensor image, so previews and rendered
//! images agree (a portrait shot shows portrait everywhere).

use std::path::Path;

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;

use crate::develop::DevelopSettings;
use crate::error::{CoreError, Result};
use crate::geometry::apply_orientation;
use crate::metadata::Orientation;
use crate::render::{CpuRenderer, RenderParams, Renderer};

/// A decoded preview as a tightly-packed RGBA8 buffer.
#[derive(Debug, Clone)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, row-major, RGBA.
    pub rgba: Vec<u8>,
}

/// Extract the best embedded preview from a RAW, if one exists. Tries the
/// full-size embedded image first, then the smaller preview/thumbnail.
pub fn embedded_preview(path: &Path) -> Result<Option<PreviewImage>> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    let params = RawDecodeParams::default();

    let dynimg = decoder
        .full_image(&src, &params)
        .map_err(|e| CoreError::Decode(e.to_string()))?
        .or(decoder
            .preview_image(&src, &params)
            .map_err(|e| CoreError::Decode(e.to_string()))?)
        .or(decoder
            .thumbnail_image(&src, &params)
            .map_err(|e| CoreError::Decode(e.to_string()))?);

    // The photo's EXIF orientation — the same value `raw::map_metadata` feeds
    // the render pipeline. Missing/unreadable metadata falls back to `Normal`
    // (an unrotated preview), never a hard error: a preview is worth showing
    // even if we can't orient it.
    let orientation = decoder
        .raw_metadata(&src, &params)
        .ok()
        .and_then(|md| md.exif.orientation)
        .map(Orientation::from_exif)
        .unwrap_or_default();

    Ok(dynimg.map(|img| {
        let rgba = img.to_rgba8();
        let (width, height) = (rgba.width(), rgba.height());
        orient_preview(rgba.into_raw(), width, height, orientation)
    }))
}

/// Produce an oriented, size-bounded gallery thumbnail. Prefer the camera's
/// reduced preview where available, avoiding full-resolution decode in the
/// usual case. A missing preview is left to the caller's render policy.
pub fn embedded_thumbnail(path: &Path, max_dim: u32) -> Result<Option<PreviewImage>> {
    if max_dim == 0 {
        return Err(CoreError::Decode("Thumbnail size must be positive".into()));
    }
    let src = RawSource::new(path).map_err(|error| CoreError::Decode(error.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|error| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;
    let params = RawDecodeParams::default();
    let preview = decoder.preview_image(&src, &params).ok().flatten();
    let image = preview
        .or_else(|| decoder.full_image(&src, &params).ok().flatten())
        .or_else(|| decoder.thumbnail_image(&src, &params).ok().flatten());
    let orientation = decoder
        .raw_metadata(&src, &params)
        .ok()
        .and_then(|md| md.exif.orientation)
        .map(Orientation::from_exif)
        .unwrap_or_default();
    Ok(image.map(|image| {
        let image = if image.width().max(image.height()) > max_dim {
            image.thumbnail(max_dim, max_dim)
        } else {
            image
        };
        let rgba = image.to_rgba8();
        let (width, height) = rgba.dimensions();
        orient_preview(rgba.into_raw(), width, height, orientation)
    }))
}

/// Render a preview straight from the RAW sensor data, for files that carry no
/// embedded preview JPEG (e.g. burst frames extracted to DNG, which store only
/// the mosaic — see [`crate::extract_frame_to_dng`]). Decodes the RAW and runs
/// the real develop pipeline at [`DevelopSettings::default`], downsampled so the
/// longer side fits `max_dim`.
///
/// Unlike [`embedded_preview`], the render pipeline already applies the RAW's
/// EXIF orientation, so the result is oriented and must **not** be passed
/// through [`orient_preview`] again.
///
/// This is a fallback: it always demosaics (the expensive stage), so callers
/// should prefer [`embedded_preview`] when a file has an embedded JPEG and cache
/// this result. `max_dim` of 0 renders full resolution.
pub fn render_preview(path: &Path, max_dim: usize) -> Result<PreviewImage> {
    render_preview_frame(path, 0, max_dim)
}

/// [`render_preview`] for one frame of a roll file. [`embedded_preview`] only
/// describes the first frame, so later frames must come from here.
pub fn render_preview_frame(path: &Path, frame: usize, max_dim: usize) -> Result<PreviewImage> {
    let raw = crate::raw::decode_editable(path, frame)?;
    let params = RenderParams::for_max_dim(&raw, max_dim);
    let out = CpuRenderer::default().render(&raw, &DevelopSettings::default(), &params)?;
    let img = out.image;
    Ok(PreviewImage {
        width: img.width as u32,
        height: img.height as u32,
        rgba: img.rgba,
    })
}

/// Build a [`PreviewImage`] from a tightly-packed RGBA8 buffer, applying the
/// EXIF `orientation`. `Orientation::Normal` is a zero-copy passthrough;
/// otherwise the buffer is rotated/mirrored (and its dimensions possibly
/// swapped) exactly as the render pipeline orients the sensor image.
fn orient_preview(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    orientation: Orientation,
) -> PreviewImage {
    if orientation == Orientation::Normal {
        return PreviewImage {
            width,
            height,
            rgba,
        };
    }
    let (rgba, w, h) = apply_orientation(&rgba, width as usize, height as usize, orientation);
    PreviewImage {
        width: w as u32,
        height: h as u32,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The roll fixture's frames are pixel-identical, so a missing frame is
    /// what shows the frame index reaches the decoder.
    #[test]
    fn a_frame_preview_asks_the_decoder_for_that_frame() {
        let Some(files) = crate::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"]) else {
            return;
        };
        let frames = crate::raw::frame_count(&files[0]).unwrap();
        let samples = |frame| crate::raw::decode_frame(&files[0], frame).unwrap().samples;
        assert!(
            samples(0) == samples(1),
            "the fixture now tells frames apart"
        );
        assert!(render_preview_frame(&files[0], frames - 1, 96).is_ok());
        assert!(render_preview_frame(&files[0], frames, 96).is_err());
    }

    #[test]
    fn normal_orientation_is_a_passthrough() {
        // 2×1 image, two distinct pixels.
        let rgba = vec![1, 2, 3, 255, 4, 5, 6, 255];
        let p = orient_preview(rgba.clone(), 2, 1, Orientation::Normal);
        assert_eq!((p.width, p.height), (2, 1));
        assert_eq!(p.rgba, rgba, "Normal leaves the buffer untouched");
    }

    #[test]
    fn rotate90_swaps_dimensions_and_matches_apply_orientation() {
        // A landscape 2×1 turned 90° must come back portrait (1×2), with the
        // exact reorientation the render pipeline uses (already tested in
        // geometry.rs — here we pin that orient_preview delegates to it).
        let rgba = vec![10, 10, 10, 255, 20, 20, 20, 255];
        let p = orient_preview(rgba.clone(), 2, 1, Orientation::Rotate90);
        assert_eq!((p.width, p.height), (1, 2), "aspect swaps on a 90° turn");

        let (want, w, h) = apply_orientation(&rgba, 2, 1, Orientation::Rotate90);
        assert_eq!((p.width as usize, p.height as usize), (w, h));
        assert_eq!(p.rgba, want, "pixels reoriented exactly like the render");
    }
}
