//! View-agnostic image metadata. This is our own domain model, deliberately
//! decoupled from `rawler`'s types so the rest of the engine (and any future
//! catalog DB or GUI) never depends on the decoder library directly.

use serde::{Deserialize, Serialize};

/// EXIF orientation (values 1..=8). Describes how the stored pixels must be
/// transformed for correct display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    Normal,
    MirrorHorizontal,
    Rotate180,
    MirrorVertical,
    MirrorHorizontalRotate270,
    Rotate90,
    MirrorHorizontalRotate90,
    Rotate270,
}

impl Default for Orientation {
    fn default() -> Self {
        Orientation::Normal
    }
}

impl Orientation {
    pub fn from_exif(v: u16) -> Self {
        match v {
            2 => Orientation::MirrorHorizontal,
            3 => Orientation::Rotate180,
            4 => Orientation::MirrorVertical,
            5 => Orientation::MirrorHorizontalRotate270,
            6 => Orientation::Rotate90,
            7 => Orientation::MirrorHorizontalRotate90,
            8 => Orientation::Rotate270,
            _ => Orientation::Normal,
        }
    }

    pub fn to_exif(self) -> u16 {
        match self {
            Orientation::Normal => 1,
            Orientation::MirrorHorizontal => 2,
            Orientation::Rotate180 => 3,
            Orientation::MirrorVertical => 4,
            Orientation::MirrorHorizontalRotate270 => 5,
            Orientation::Rotate90 => 6,
            Orientation::MirrorHorizontalRotate90 => 7,
            Orientation::Rotate270 => 8,
        }
    }

    /// Whether applying this orientation swaps width and height.
    pub fn swaps_dimensions(self) -> bool {
        matches!(
            self,
            Orientation::MirrorHorizontalRotate270
                | Orientation::Rotate90
                | Orientation::MirrorHorizontalRotate90
                | Orientation::Rotate270
        )
    }
}

/// Geographic coordinate, decimal degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GpsCoord {
    pub latitude: f64,
    pub longitude: f64,
}

/// The clean, serializable metadata record for a single image. Everything the
/// catalog caches and the UI displays comes from here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageMetadata {
    pub make: String,
    pub model: String,
    pub lens: Option<String>,

    pub iso: Option<u32>,
    /// Shutter speed in seconds.
    pub shutter_speed: Option<f64>,
    /// Aperture as an f-number, e.g. 4.0 for f/4.
    pub aperture: Option<f64>,
    /// Focal length in millimeters.
    pub focal_length: Option<f64>,

    /// Capture time as recorded by the camera (no timezone), ISO-ish string
    /// "YYYY-MM-DDTHH:MM:SS". Kept as string to faithfully preserve what the
    /// camera wrote; parsing into a typed datetime happens at the catalog layer.
    pub captured_at: Option<String>,

    pub orientation: Orientation,

    /// Raw sensor dimensions (before any orientation transform).
    pub width: u32,
    pub height: u32,

    /// Color filter array pattern, e.g. "RGGB".
    pub cfa_pattern: String,
    pub bits_per_sample: u8,
    pub white_level: u32,
    pub black_levels: Vec<f32>,
    /// As-shot white balance multipliers [r, g1, b, g2].
    pub wb_coeffs: [f32; 4],

    pub gps: Option<GpsCoord>,

    pub copyright: Option<String>,
    pub artist: Option<String>,
}

impl ImageMetadata {
    /// Megapixel count of the raw sensor image.
    pub fn megapixels(&self) -> f64 {
        (self.width as f64 * self.height as f64) / 1_000_000.0
    }

    /// Human-friendly shutter speed, e.g. "1/250" or "2.0".
    pub fn shutter_display(&self) -> Option<String> {
        self.shutter_speed.map(|s| {
            if s >= 1.0 {
                format!("{s:.1}")
            } else if s > 0.0 {
                format!("1/{}", (1.0 / s).round() as u64)
            } else {
                "0".to_string()
            }
        })
    }
}
