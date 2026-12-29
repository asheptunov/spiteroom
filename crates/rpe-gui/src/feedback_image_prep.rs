//! Off-thread image validation, encoding, and preview decoding for feedback.

use std::path::Path;

use egui::ColorImage;
use rpe_intake::{prepare_image, ImageLimits, ImageRole, ImageSource, PrepareError};

use super::Picture;

/// Far more than any photo or screenshot. Larger files are not read.
const LARGEST_FILE: u64 = 128 * 1024 * 1024;
pub(super) const NO_SCREENSHOT: &str = "Couldn't take a screenshot. Try again.";

fn explain(error: PrepareError) -> &'static str {
    match error {
        PrepareError::Unsupported => "This file isn't a JPEG or PNG image.",
        PrepareError::TooLarge => "This image is too large to open.",
        PrepareError::Unreadable(_) => "This image couldn't be read.",
        PrepareError::CannotShrink => "This image couldn't be made small enough to send.",
    }
}

pub(super) fn read(path: &Path, limits: &ImageLimits) -> Result<Picture, &'static str> {
    const UNREADABLE: &str = "This file couldn't be opened.";
    let data = std::fs::metadata(path).map_err(|_| UNREADABLE)?;
    if data.is_dir() {
        return Err("Folders can't be attached.");
    }
    if data.len() > LARGEST_FILE {
        return Err(explain(PrepareError::TooLarge));
    }
    let bytes = std::fs::read(path).map_err(|_| UNREADABLE)?;
    let jpeg_or_png = bytes.starts_with(&[0xff, 0xd8, 0xff]) || bytes.starts_with(b"\x89PNG");
    if !jpeg_or_png {
        return Err(explain(PrepareError::Unsupported));
    }
    finish(
        ImageSource::File(&bytes),
        ImageRole::SupportingImage,
        limits,
    )
}

pub(super) fn screenshot(shot: &ColorImage, limits: &ImageLimits) -> Result<Picture, String> {
    // What is on screen is opaque, whatever the frame buffer's alpha says.
    let pixels: Vec<u8> = shot
        .pixels
        .iter()
        .flat_map(|p| [p.r(), p.g(), p.b(), 255])
        .collect();
    let source = ImageSource::Rgba {
        width: shot.width() as u32,
        height: shot.height() as u32,
        pixels: &pixels,
    };
    finish(source, ImageRole::Screenshot, limits).map_err(|_| NO_SCREENSHOT.to_owned())
}

fn finish(
    source: ImageSource<'_>,
    role: ImageRole,
    limits: &ImageLimits,
) -> Result<Picture, &'static str> {
    let mut image = prepare_image(source, limits).map_err(explain)?;
    image.role = role;
    Picture::new(image).ok_or(explain(PrepareError::Unreadable(String::new())))
}
