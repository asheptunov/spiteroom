//! Encode a developed [`RenderedImage`] into a deliverable file format. This is
//! the view-agnostic seam between the render pipeline's RGBA8 product and the
//! bytes written to disk — the GUI's Export action rides on it.
//!
//! JPEG is the first (and currently only) format; [`ExportFormat`] is the
//! extension point for PNG / TIFF / 16-bit output later — at which point the
//! CLI's ad-hoc `image::save_buffer` call can route through here too.

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};

use crate::error::Result;
use crate::render::RenderedImage;

/// Default JPEG quality (1–100). Maximum quality by default; the size/quality
/// tradeoff is the user's call via the Export dialog's slider, not ours.
pub const DEFAULT_JPEG_QUALITY: u8 = 100;

/// A target file format for [`encode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// Baseline JPEG at the given quality (1–100). Has no alpha channel.
    Jpeg { quality: u8 },
}

impl ExportFormat {
    /// The conventional lowercase file extension for this format (no dot).
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Jpeg { .. } => "jpg",
        }
    }
}

/// Encode `image` to `format`, returning the complete file bytes. The caller
/// owns where they go (disk, network, …), keeping this seam side-effect free.
pub fn encode(image: &RenderedImage, format: ExportFormat) -> Result<Vec<u8>> {
    match format {
        ExportFormat::Jpeg { quality } => encode_jpeg(image, quality, None),
    }
}

/// Encode the same file for a text transport such as MCP.
pub fn encode_base64(image: &RenderedImage, format: ExportFormat) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    Ok(STANDARD.encode(encode(image, format)?))
}

/// Embed the original ICC bytes for an image already converted to the matching
/// device RGB. This function only tags the data. It never converts it again.
pub fn encode_profiled_jpeg(image: &RenderedImage, quality: u8, icc: Vec<u8>) -> Result<Vec<u8>> {
    if icc.is_empty() {
        return Err(crate::CoreError::OutputColor("Missing ICC profile".into()));
    }
    encode_jpeg(image, quality, Some(icc))
}

fn encode_jpeg(image: &RenderedImage, quality: u8, icc: Option<Vec<u8>>) -> Result<Vec<u8>> {
    // JPEG carries no alpha, so drop it: RGBA8 -> packed RGB8.
    let mut rgb = Vec::with_capacity(image.width * image.height * 3);
    for px in image.rgba.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut buf = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100));
    if let Some(profile) = icc {
        encoder
            .set_icc_profile(profile)
            .map_err(image::ImageError::Unsupported)?;
    }
    encoder.write_image(
        &rgb,
        image.width as u32,
        image.height as u32,
        ExtendedColorType::Rgb8,
    )?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: usize, height: usize, rgba: [u8; 4]) -> RenderedImage {
        RenderedImage {
            width,
            height,
            rgba: rgba
                .iter()
                .copied()
                .cycle()
                .take(width * height * 4)
                .collect(),
        }
    }

    #[test]
    fn text_transport_preserves_the_exact_jpeg() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let image = solid(8, 4, [200, 100, 50, 255]);
        let format = ExportFormat::Jpeg { quality: 80 };
        let text = encode_base64(&image, format).unwrap();
        assert_eq!(
            STANDARD.decode(text).unwrap(),
            encode(&image, format).unwrap()
        );
    }

    #[test]
    fn missing_profile_is_rejected() {
        assert!(encode_profiled_jpeg(&solid(2, 2, [0; 4]), 100, Vec::new()).is_err());
    }

    #[test]
    fn jpeg_has_magic_and_round_trips_dimensions() {
        let img = solid(8, 4, [200, 100, 50, 255]);
        let bytes = encode(
            &img,
            ExportFormat::Jpeg {
                quality: DEFAULT_JPEG_QUALITY,
            },
        )
        .unwrap();

        // JPEG SOI marker.
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);

        let decoded = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (8, 4));
        // A flat color survives JPEG well within tolerance (no alpha in output).
        let px = decoded.get_pixel(0, 0).0;
        assert!((px[0] as i32 - 200).abs() <= 4, "r drifted: {px:?}");
        assert!((px[1] as i32 - 100).abs() <= 4, "g drifted: {px:?}");
        assert!((px[2] as i32 - 50).abs() <= 4, "b drifted: {px:?}");
    }

    #[test]
    fn quality_is_clamped_not_panicking() {
        let img = solid(4, 4, [0, 0, 0, 255]);
        // quality 0 would be rejected by the encoder; encode() clamps to 1.
        assert!(encode(&img, ExportFormat::Jpeg { quality: 0 }).is_ok());
    }

    #[test]
    fn default_quality_is_maximum() {
        assert_eq!(DEFAULT_JPEG_QUALITY, 100);
    }
}
