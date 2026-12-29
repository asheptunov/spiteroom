//! Turns a picture the person chose into a file that may be sent: upright, sRGB,
//! within the limits, and holding nothing but pixels.

use std::error::Error;
use std::fmt;
use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
    Rgb, RgbImage,
};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};

use crate::contract_v2::{sha256_hex, ImageLimits, ImageMediaType, ImageRole};

/// The largest file, edge, area and decoded size that are opened at all.
const MAX_INPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_INPUT_EDGE: u32 = 32_768;
const MAX_INPUT_PIXELS: u64 = 128 * 1_000_000;
const MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PROFILE_BYTES: usize = 8 * 1024 * 1024;
const JPEG_QUALITIES: [u8; 5] = [90, 80, 70, 60, 50];
/// Below this longest edge a shrunken picture no longer shows a problem.
const SMALLEST_EDGE: u32 = 640;

#[derive(Debug, Clone, Copy)]
pub enum ImageSource<'a> {
    /// A whole image file. PNG is kept as PNG when it fits.
    File(&'a [u8]),
    /// Straight (not premultiplied) sRGB pixels, row by row: a screenshot.
    Rgba {
        width: u32,
        height: u32,
        pixels: &'a [u8],
    },
}

/// What happened to the colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorHandling {
    /// There was no profile, so the pixels are taken to be sRGB.
    AssumedSrgb,
    ConvertedToSrgb,
    /// The embedded profile could not be used. Colors may look different.
    ProfileIgnored,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PreparedImage {
    pub width: u32,
    pub height: u32,
    pub media_type: ImageMediaType,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub role: ImageRole,
    pub color: ColorHandling,
}

impl fmt::Debug for PreparedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PreparedImage({} x {}, {}, {} bytes)",
            self.width,
            self.height,
            self.media_type.as_str(),
            self.bytes.len()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareError {
    /// Not a kind of image this app reads.
    Unsupported,
    /// Too large to open.
    TooLarge,
    /// Damaged, empty or inconsistent.
    Unreadable(String),
    /// Can't be made small enough to send and stay readable.
    CannotShrink,
}

impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("this kind of image can't be read"),
            Self::TooLarge => f.write_str("the image is too large to open"),
            Self::Unreadable(why) => write!(f, "the image can't be read: {why}"),
            Self::CannotShrink => f.write_str("the image can't be made small enough to send"),
        }
    }
}

impl Error for PrepareError {}

struct Pixels {
    rgb: RgbImage,
    color: ColorHandling,
    lossless: bool,
}

pub fn prepare_image(
    source: ImageSource<'_>,
    limits: &ImageLimits,
) -> Result<PreparedImage, PrepareError> {
    let pixels = match source {
        ImageSource::File(bytes) => decode(bytes)?,
        ImageSource::Rgba {
            width,
            height,
            pixels,
        } => {
            check_size(width, height)?;
            if pixels.len() as u64 != u64::from(width) * u64::from(height) * 4 {
                return Err(PrepareError::Unreadable(
                    "pixel count does not match the size".into(),
                ));
            }
            Pixels {
                rgb: RgbImage::from_fn(width, height, |x, y| {
                    let at = (y as usize * width as usize + x as usize) * 4;
                    over_white([pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]])
                }),
                color: ColorHandling::AssumedSrgb,
                lossless: true,
            }
        }
    };
    encode_within(pixels, limits)
}

fn check_size(width: u32, height: u32) -> Result<(), PrepareError> {
    if width == 0 || height == 0 {
        return Err(PrepareError::Unreadable("the image is empty".into()));
    }
    if width > MAX_INPUT_EDGE
        || height > MAX_INPUT_EDGE
        || u64::from(width) * u64::from(height) > MAX_INPUT_PIXELS
    {
        return Err(PrepareError::TooLarge);
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Pixels, PrepareError> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(PrepareError::TooLarge);
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(unreadable)?;
    let format = reader.format().ok_or(PrepareError::Unsupported)?;
    let mut bounds = Limits::default();
    bounds.max_image_width = Some(MAX_INPUT_EDGE);
    bounds.max_image_height = Some(MAX_INPUT_EDGE);
    bounds.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(bounds);
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    if decoder.total_bytes() > MAX_DECODED_BYTES {
        return Err(PrepareError::TooLarge);
    }
    let profile = decoder.icc_profile().ok().flatten();
    // A damaged orientation tag is no reason to refuse the picture.
    let orientation = decoder.orientation().ok();
    let gray = !decoder.color_type().has_color();
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    if let Some(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    let mut rgb = if decoded.color().has_alpha() {
        let rgba = decoded.into_rgba8();
        RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            over_white(rgba.get_pixel(x, y).0)
        })
    } else {
        decoded.into_rgb8()
    };
    let color = match profile {
        None => ColorHandling::AssumedSrgb,
        Some(profile) => match convert_to_srgb(&mut rgb, &profile, gray) {
            Some(()) => ColorHandling::ConvertedToSrgb,
            None => ColorHandling::ProfileIgnored,
        },
    };
    Ok(Pixels {
        rgb,
        color,
        lossless: format == ImageFormat::Png,
    })
}

/// Hidden colors under transparent pixels must not be sent.
fn over_white([r, g, b, a]: [u8; 4]) -> Rgb<u8> {
    let mix = |c: u8| {
        let (c, a) = (u32::from(c), u32::from(a));
        ((c * a + 255 * (255 - a) + 127) / 255) as u8
    };
    Rgb([mix(r), mix(g), mix(b)])
}

fn convert_to_srgb(rgb: &mut RgbImage, profile: &[u8], gray: bool) -> Option<()> {
    if profile.len() > MAX_PROFILE_BYTES {
        return None;
    }
    let source = ColorProfile::new_from_slice(profile).ok()?;
    let (layout, input) = match (source.color_space, gray) {
        (DataColorSpace::Rgb, false) => (Layout::Rgb, rgb.as_raw().clone()),
        (DataColorSpace::Gray, true) => (Layout::Gray, rgb.pixels().map(|p| p[0]).collect()),
        _ => return None,
    };
    let transform = source
        .create_transform_8bit(
            layout,
            &ColorProfile::new_srgb(),
            Layout::Rgb,
            TransformOptions::default(),
        )
        .ok()?;
    let mut output = vec![0; rgb.as_raw().len()];
    transform.transform(&input, &mut output).ok()?;
    rgb.copy_from_slice(&output);
    Some(())
}

/// The largest size within both the edge and the area limit.
fn fitting_size(width: u32, height: u32, limits: &ImageLimits) -> (u32, u32) {
    let edge = f64::from(limits.max_edge_pixels) / f64::from(width.max(height));
    let area = (limits.max_pixels as f64 / (f64::from(width) * f64::from(height))).sqrt();
    let scale = edge.min(area).min(1.0);
    let side = |v: u32| ((f64::from(v) * scale).floor() as u32).max(1);
    (side(width), side(height))
}

fn encode_within(pixels: Pixels, limits: &ImageLimits) -> Result<PreparedImage, PrepareError> {
    let (width, height) = fitting_size(pixels.rgb.width(), pixels.rgb.height(), limits);
    let floor = width.max(height).min(SMALLEST_EDGE);
    let mut scale = 1.0_f64;
    let mut current = resized(&pixels.rgb, width, height);
    loop {
        let fits = |bytes: &Vec<u8>| bytes.len() as u64 <= limits.max_bytes;
        let full_size = scale >= 1.0;
        let mut found = None;
        if limits.png && (!limits.jpeg || (pixels.lossless && full_size)) {
            found = Some(png(&current)?)
                .filter(fits)
                .map(|bytes| (ImageMediaType::Png, bytes));
        }
        if found.is_none() && limits.jpeg {
            for quality in JPEG_QUALITIES {
                let bytes = jpeg(&current, quality)?;
                if fits(&bytes) {
                    found = Some((ImageMediaType::Jpeg, bytes));
                    break;
                }
            }
        }
        if let Some((media_type, bytes)) = found {
            return Ok(PreparedImage {
                width: current.width(),
                height: current.height(),
                media_type,
                sha256: sha256_hex(&bytes),
                bytes,
                role: ImageRole::default(),
                color: pixels.color,
            });
        }
        let longest = current.width().max(current.height());
        if longest <= floor {
            return Err(PrepareError::CannotShrink);
        }
        scale *= 0.8;
        let longest_wanted = (f64::from(width.max(height)) * scale).round().max(1.0);
        scale = longest_wanted.max(f64::from(floor)) / f64::from(width.max(height));
        let side = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
        current = resized(&pixels.rgb, side(width), side(height));
    }
}

fn resized(image: &RgbImage, width: u32, height: u32) -> RgbImage {
    if (width, height) == image.dimensions() {
        image.clone()
    } else {
        imageops::resize(image, width, height, FilterType::Triangle)
    }
}

fn png(image: &RgbImage) -> Result<Vec<u8>, PrepareError> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(unreadable)?;
    Ok(bytes)
}

fn jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, PrepareError> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(unreadable)?;
    Ok(bytes)
}

fn unreadable(error: impl fmt::Display) -> PrepareError {
    PrepareError::Unreadable(error.to_string())
}

fn decode_error(error: image::ImageError) -> PrepareError {
    match error {
        image::ImageError::Unsupported(_) => PrepareError::Unsupported,
        image::ImageError::Limits(_) => PrepareError::TooLarge,
        other => unreadable(other),
    }
}
