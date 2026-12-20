//! Metadata-only RAW probes for import and camera profile matching.
use super::{
    catch_decoder_panic, map_metadata, CoreError, ImageMetadata, Path, RawDecodeParams, RawSource,
    Result,
};

/// Read only metadata (incl. sensor specs) without decompressing pixel data.
/// Uses rawler's "dummy" decode path, so this stays cheap for bulk import.
/// Equivalent to [`probe_frame`] with frame 0 (the only frame, for non-rolls).
pub fn probe(path: &Path) -> Result<ImageMetadata> {
    probe_frame(path, 0)
}

/// [`probe`] for one frame of a multi-frame roll file (0-based; see
/// [`super::frame_count`]). Out-of-range frames surface as a decode error.
pub fn probe_frame(path: &Path, frame: usize) -> Result<ImageMetadata> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    catch_decoder_panic(path, || probe_inner(path, frame))
}

fn probe_inner(path: &Path, frame: usize) -> Result<ImageMetadata> {
    let src = RawSource::new(path).map_err(|e| CoreError::Decode(e.to_string()))?;
    let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    probe_metadata(decoder.as_ref(), &src, frame)
}

pub(super) fn probe_metadata(
    decoder: &dyn rawler::decoders::Decoder,
    src: &RawSource,
    frame: usize,
) -> Result<ImageMetadata> {
    let params = RawDecodeParams { image_index: frame };
    let md = decoder
        .raw_metadata(src, &params)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    // dummy=true: fills dimensions/cfa/levels/wb but skips pixel decompression.
    let raw = decoder
        .raw_image(src, &params, true)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    Ok(map_metadata(&md, &raw))
}
