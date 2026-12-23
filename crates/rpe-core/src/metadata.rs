//! View-agnostic image metadata. This is our own domain model, deliberately
//! decoupled from `rawler`'s types so the rest of the engine (and any future
//! catalog DB or GUI) never depends on the decoder library directly.

use serde::{Deserialize, Serialize};

/// EXIF orientation (values 1..=8). Describes how the stored pixels must be
/// transformed for correct display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Orientation {
    #[default]
    Normal,
    MirrorHorizontal,
    Rotate180,
    MirrorVertical,
    MirrorHorizontalRotate270,
    Rotate90,
    MirrorHorizontalRotate90,
    Rotate270,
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

/// The valid sensor region within the decoded mosaic, in raw pixel coordinates:
/// `[x, y, width, height]`. RAWs carry optically-masked borders (used by the
/// camera for black-level calibration); rendering trims to this rectangle.
pub type ActiveArea = [u32; 4];

/// Identity (no-op) 3×3 color matrix.
pub const IDENTITY_COLOR_MATRIX: [[f32; 3]; 3] =
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The serde default when a catalog predates the `color_matrix` field or a
/// decoder doesn't supply one.
fn identity_color_matrix() -> [[f32; 3]; 3] {
    IDENTITY_COLOR_MATRIX
}

/// The serde default when a catalog predates the `cpp` field: everything
/// importable before then was a 1-sample-per-photosite mosaic.
fn default_cpp() -> u8 {
    1
}

/// A single CFA (Bayer) color channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfaColor {
    Red,
    Green,
    Blue,
}

impl CfaColor {
    /// Plane index used by the render pipeline (0=R, 1=G, 2=B).
    pub fn plane(self) -> usize {
        match self {
            CfaColor::Red => 0,
            CfaColor::Green => 1,
            CfaColor::Blue => 2,
        }
    }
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

    /// Color filter array pattern, e.g. "RGGB" (top-left aligned to pixel 0,0).
    pub cfa_pattern: String,
    /// Components per photosite as decoded. `1` is a true CFA mosaic (Bayer,
    /// X-Trans). `3` means the decoder already produced interpolated per-pixel
    /// color — e.g. Canon/Nikon **sRAW/mRAW** (chroma-subsampled YCbCr) or a
    /// linear DNG — which is *not* demosaic-able sensor data. Defaults to 1 for
    /// catalogs that predate this field.
    #[serde(default = "default_cpp")]
    pub cpp: u8,
    pub bits_per_sample: u8,
    pub white_level: u32,
    pub black_levels: Vec<f32>,
    /// As-shot white balance multipliers [r, g1, b, g2].
    pub wb_coeffs: [f32; 4],

    /// XYZ(D65)→camera-native color matrix. Inverted (and chained with the
    /// sRGB primaries) by the render pipeline to map sensor RGB into sRGB.
    /// Defaults to identity for catalogs that predate this field.
    #[serde(default = "identity_color_matrix")]
    pub color_matrix: [[f32; 3]; 3],

    /// Valid (non-masked) sensor rectangle; `None` means the full frame.
    #[serde(default)]
    pub active_area: Option<ActiveArea>,

    /// The camera's recommended crop rectangle `[x, y, w, h]` (absolute sensor
    /// coordinates) — what in-camera JPEGs and Lightroom render, typically a
    /// hair smaller than the active area. `None` for catalogs that predate the
    /// field or decoders that don't report one.
    #[serde(default)]
    pub crop_area: Option<ActiveArea>,

    pub gps: Option<GpsCoord>,

    pub copyright: Option<String>,
    pub artist: Option<String>,
}

impl ImageMetadata {
    /// Megapixel count of the raw sensor image.
    pub fn megapixels(&self) -> f64 {
        (self.width as f64 * self.height as f64) / 1_000_000.0
    }

    /// CFA repeat dimensions `(width, height)` implied by the pattern string,
    /// following the decoder's convention (a `w×h` pattern is the row-major
    /// concatenation of its cells, so its length fixes the shape): 4 → 2×2
    /// Bayer, 36 → 6×6 X-Trans, 16 → 2×8, 144 → 12×12. Anything else (empty or
    /// an unrecognized length) falls back to 2×2, which [`Self::cfa_color_at`]
    /// then treats as RGGB.
    pub fn cfa_dims(&self) -> (usize, usize) {
        match self.cfa_pattern.len() {
            36 => (6, 6),
            16 => (2, 8),
            144 => (12, 12),
            _ => (2, 2),
        }
    }

    /// CFA color at sensor pixel (`row`, `col`), with the pattern's first
    /// character aligned to pixel (0,0). Handles arbitrary repeat shapes
    /// ([`Self::cfa_dims`]) — 2×2 Bayer and 6×6 X-Trans alike. Coordinates are
    /// absolute sensor coordinates so the mosaic phase is preserved even after
    /// cropping to the active area. A pattern whose length doesn't match its
    /// inferred shape (or an unrecognized one) falls back to RGGB.
    pub fn cfa_color_at(&self, row: usize, col: usize) -> CfaColor {
        let pat = self.cfa_pattern.as_bytes();
        let (w, h) = self.cfa_dims();
        let idx = if pat.len() == w * h {
            (row % h) * w + (col % w)
        } else {
            // Unrecognized pattern: behave as a 2×2 RGGB sensor.
            return match (row % 2) * 2 + (col % 2) {
                0 => CfaColor::Red,
                3 => CfaColor::Blue,
                _ => CfaColor::Green,
            };
        };
        match pat[idx] {
            b'R' => CfaColor::Red,
            b'B' => CfaColor::Blue,
            _ => CfaColor::Green,
        }
    }

    /// Whether the render pipeline can fully develop this file's mosaic. True
    /// for 1-sample-per-photosite, 3-color RGB CFAs (Bayer, X-Trans); false for
    /// 4-color sensors (RGBE/CYGM), empty/linear patterns, or subsampled
    /// sRAW/mRAW variants (`cpp != 1`, whose data isn't a mosaic even though the
    /// camera reports a CFA). Non-renderable files can still be imported,
    /// catalogued, and shown via their embedded preview.
    pub fn is_renderable(&self) -> bool {
        let pat = self.cfa_pattern.as_bytes();
        self.cpp == 1 && !pat.is_empty() && pat.iter().all(|c| matches!(c, b'R' | b'G' | b'B'))
    }

    /// Whether developing this file gives a picture of the photo at all. False
    /// for files with several values per pixel (`cpp != 1`): read as a mosaic,
    /// they come out pink and doubled (#593). Broader than
    /// [`Self::is_renderable`], which also rejects monochrome and four-color
    /// sensors. Those develop with approximate color.
    pub fn is_editable(&self) -> bool {
        self.cpp == 1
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::XTRANS;

    fn meta(cfa: &str) -> ImageMetadata {
        ImageMetadata {
            make: "m".into(),
            model: "m".into(),
            lens: None,
            iso: None,
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: 4,
            height: 4,
            cfa_pattern: cfa.into(),
            cpp: 1,
            bits_per_sample: 16,
            white_level: 16383,
            black_levels: vec![0.0; 4],
            wb_coeffs: [1.0; 4],
            color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        }
    }

    #[test]
    fn cfa_color_at_rggb() {
        let m = meta("RGGB");
        assert_eq!(m.cfa_color_at(0, 0), CfaColor::Red);
        assert_eq!(m.cfa_color_at(0, 1), CfaColor::Green);
        assert_eq!(m.cfa_color_at(1, 0), CfaColor::Green);
        assert_eq!(m.cfa_color_at(1, 1), CfaColor::Blue);
        // Pattern tiles across the sensor.
        assert_eq!(m.cfa_color_at(2, 2), CfaColor::Red);
        assert_eq!(m.cfa_color_at(3, 3), CfaColor::Blue);
    }

    #[test]
    fn cfa_color_at_bggr() {
        let m = meta("BGGR");
        assert_eq!(m.cfa_color_at(0, 0), CfaColor::Blue);
        assert_eq!(m.cfa_color_at(1, 1), CfaColor::Red);
    }

    #[test]
    fn cfa_color_at_falls_back_for_unknown_pattern() {
        let m = meta("XTRANS");
        assert_eq!(m.cfa_color_at(0, 0), CfaColor::Red); // RGGB fallback
    }

    #[test]
    fn cfa_dims_inferred_from_pattern_length() {
        assert_eq!(meta("RGGB").cfa_dims(), (2, 2));
        assert_eq!(meta(XTRANS).cfa_dims(), (6, 6));
        assert_eq!(meta("XTRANS").cfa_dims(), (2, 2)); // unrecognized length
    }

    #[test]
    fn cfa_color_at_xtrans_6x6() {
        let m = meta(XTRANS);
        // Hand-checked cells from the decoder's 6×6 X-Trans layout.
        assert_eq!(m.cfa_color_at(0, 0), CfaColor::Green);
        assert_eq!(m.cfa_color_at(0, 2), CfaColor::Red);
        assert_eq!(m.cfa_color_at(0, 5), CfaColor::Blue);
        assert_eq!(m.cfa_color_at(2, 0), CfaColor::Blue);
        assert_eq!(m.cfa_color_at(2, 1), CfaColor::Red);
        assert_eq!(m.cfa_color_at(2, 3), CfaColor::Red);
        assert_eq!(m.cfa_color_at(5, 0), CfaColor::Red);
        assert_eq!(m.cfa_color_at(5, 3), CfaColor::Blue);
        // Pattern tiles across the whole sensor (period 6 in both axes), so a
        // cell repeats every +6 in either axis.
        assert_eq!(m.cfa_color_at(6, 6), CfaColor::Green);
        assert_eq!(m.cfa_color_at(8, 6), CfaColor::Blue); // == cell (2, 0)
    }

    #[test]
    fn is_renderable_for_rgb_cfas_only() {
        assert!(meta("RGGB").is_renderable()); // Bayer
        assert!(meta(XTRANS).is_renderable()); // X-Trans
        assert!(!meta("CYGM").is_renderable()); // 4-color CMY sensor
        assert!(!meta("RGBE").is_renderable()); // 4-color RGBE sensor
        assert!(!meta("").is_renderable()); // linear / no mosaic
    }

    #[test]
    fn is_renderable_false_for_subsampled_sraw() {
        // A Nikon/Canon sRAW decodes to 3 components per pixel: the camera
        // still reports its CFA name, but the data is not a mosaic and must
        // not be fed to the demosaic.
        let mut m = meta("RGGB");
        m.cpp = 3;
        assert!(!m.is_renderable());
        assert!(!m.is_editable());
        // Approximate color is still a picture, so these stay editable.
        assert!(meta("CYGM").is_editable());
        assert!(meta("").is_editable());
    }

    #[test]
    fn color_matrix_and_active_area_default_when_absent() {
        // Older catalogs serialized metadata without these fields; they must
        // still deserialize, defaulting to identity / full-frame.
        let json = serde_json::to_value(meta("RGGB")).unwrap();
        let mut obj = json.as_object().unwrap().clone();
        obj.remove("color_matrix");
        obj.remove("active_area");
        obj.remove("cpp");
        let back: ImageMetadata = serde_json::from_value(serde_json::Value::Object(obj)).unwrap();
        assert_eq!(
            back.color_matrix,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
        assert_eq!(back.active_area, None);
        assert_eq!(back.cpp, 1); // pre-cpp catalogs were all mosaic files
    }
}
