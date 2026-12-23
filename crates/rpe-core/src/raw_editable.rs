//! Which files can be developed at all (#593).
use super::{decode_frame, CoreError, DecodedRaw, ImageMetadata, Path, Result};

/// Whether developing this file gives a picture of the photo at all. False for
/// files with several values per pixel (`cpp != 1`): read as a mosaic, they
/// come out pink and doubled. Broader than [`ImageMetadata::is_renderable`],
/// which also rejects monochrome and four-color sensors. Those develop with
/// approximate color.
pub fn is_editable(metadata: &ImageMetadata) -> bool {
    metadata.cpp == 1
}

/// [`decode_frame`] for developing the photo: display, export, masks. Fails with
/// [`CoreError::PreviewOnly`] where the result would not be a picture of it.
pub fn decode_editable(path: &Path, frame: usize) -> Result<DecodedRaw> {
    let raw = decode_frame(path, frame)?;
    if is_editable(&raw.metadata) {
        Ok(raw)
    } else {
        Err(CoreError::PreviewOnly)
    }
}
