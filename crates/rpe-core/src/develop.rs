//! Non-destructive edit model. [`DevelopSettings`] is a pure, serializable
//! description of adjustments. It never touches pixels itself — the render
//! pipeline interprets it. Every field defaults to an identity (no-op) value,
//! so a freshly imported photo has `DevelopSettings::default()` applied.

use serde::{Deserialize, Serialize};

use crate::metadata::Orientation;

/// Current schema version, bumped when the serialized shape changes so old
/// catalogs can be migrated.
pub const DEVELOP_SCHEMA_VERSION: u32 = 1;

/// White balance treatment.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WhiteBalance {
    /// Use the camera's as-shot multipliers (the default).
    #[default]
    AsShot,
    /// Explicit color temperature (Kelvin) and tint (green/magenta, -150..150).
    Custom { temperature: f32, tint: f32 },
}

/// A crop rectangle in normalized [0,1] coordinates relative to the oriented
/// image, plus a straightening angle in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            angle: 0.0,
        }
    }
}

impl Crop {
    /// Whether this crop is the full-frame, unrotated identity.
    pub fn is_full_frame(&self) -> bool {
        *self == Crop::default()
    }
}

/// The complete set of develop adjustments for one photo (or virtual copy).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DevelopSettings {
    pub version: u32,

    pub white_balance: WhiteBalance,

    /// Exposure in stops (EV), default 0.0.
    pub exposure: f32,
    /// Contrast, -100..=100.
    pub contrast: f32,
    /// Tone region adjustments, each -100..=100.
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,

    /// Color, each -100..=100.
    pub vibrance: f32,
    pub saturation: f32,

    /// Geometry. `None` crop means full frame; orientation override rotates on
    /// top of the EXIF orientation (e.g. user-applied 90° turns).
    pub crop: Option<Crop>,
    pub orientation: Option<Orientation>,
}

impl Default for DevelopSettings {
    fn default() -> Self {
        DevelopSettings {
            version: DEVELOP_SCHEMA_VERSION,
            white_balance: WhiteBalance::default(),
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            crop: None,
            orientation: None,
        }
    }
}

impl DevelopSettings {
    /// True when no adjustment has been made (settings equal the default).
    pub fn is_identity(&self) -> bool {
        *self == DevelopSettings::default()
    }

    /// Reset to defaults (clears all edits).
    pub fn reset(&mut self) {
        *self = DevelopSettings::default();
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_identity() {
        assert!(DevelopSettings::default().is_identity());
    }

    #[test]
    fn edited_is_not_identity() {
        let mut d = DevelopSettings {
            exposure: 0.5,
            ..Default::default()
        };
        assert!(!d.is_identity());
        d.reset();
        assert!(d.is_identity());
    }

    #[test]
    fn json_roundtrip_including_custom_wb() {
        let d = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 6200.0,
                tint: 8.0,
            },
            contrast: -15.0,
            crop: Some(Crop {
                x: 0.1,
                y: 0.1,
                width: 0.8,
                height: 0.8,
                angle: 1.5,
            }),
            ..Default::default()
        };
        let json = d.to_json().unwrap();
        let back = DevelopSettings::from_json(&json).unwrap();
        assert_eq!(d, back);
    }
}
