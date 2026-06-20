//! Embedded preview extraction. RAW files carry a camera-rendered JPEG; pulling
//! it is far cheaper than decoding + demosaicing the sensor, so it's how we show
//! real images before the full render pipeline exists.
//!
//! Returns a plain RGBA8 buffer ([`PreviewImage`]) so views don't depend on the
//! `image` crate or `rawler` directly.

use std::path::Path;

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;

use crate::error::{CoreError, Result};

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

    Ok(dynimg.map(|img| {
        let rgba = img.to_rgba8();
        PreviewImage {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
        }
    }))
}
