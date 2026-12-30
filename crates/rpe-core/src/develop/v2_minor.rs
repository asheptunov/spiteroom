//! The minor version of V2 saved with each edit.
//! Read `docs/V2_VERSIONS.md` before changing how V2 renders.

use serde::{Deserialize, Serialize};

use super::{DevelopSettings, ProcessVersion};

/// One number selects all V2 processing. V1 edits ignore it.
/// An unknown number fails to load, so a newer edit cannot silently change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum V2Minor {
    /// Spiteroom 0.6.0. It saved no number, so this is also the missing value.
    #[default]
    V2_0,
    /// New noise model, noise reduction, sharpening, Recover fine detail,
    /// Camera tone and AI Denoise blend.
    V2_1,
    /// Color noise reduction lets less color run across faint edges. New
    /// Highlights, Shadows, Vibrance and Dehaze, and a new fit of Camera tone.
    V2_2,
}

impl V2Minor {
    /// The version that new V2 edits use.
    pub const LATEST: Self = Self::V2_2;

    pub(super) fn is_first(&self) -> bool {
        *self == Self::V2_0
    }
}

impl From<V2Minor> for u8 {
    fn from(minor: V2Minor) -> Self {
        match minor {
            V2Minor::V2_0 => 0,
            V2Minor::V2_1 => 1,
            V2Minor::V2_2 => 2,
        }
    }
}

impl TryFrom<u8> for V2Minor {
    type Error = String;

    fn try_from(minor: u8) -> Result<Self, String> {
        match minor {
            0 => Ok(Self::V2_0),
            1 => Ok(Self::V2_1),
            2 => Ok(Self::V2_2),
            _ => Err(format!(
                "this edit uses V2.{minor}, which needs a newer version of {}",
                crate::brand::DISPLAY_NAME
            )),
        }
    }
}

/// Whether to replay the V2 processing of Spiteroom 0.6.0.
/// V1 never does, whatever number is saved with it.
pub fn uses_v2_0(edit: &DevelopSettings) -> bool {
    edit.process_version == ProcessVersion::V2 && edit.v2_minor == V2Minor::V2_0
}
