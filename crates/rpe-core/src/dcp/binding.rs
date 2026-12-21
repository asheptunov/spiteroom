//! A saved profile ID is data, never a filesystem path or a display name.
use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use super::{CameraInput, CameraProfile, CameraTransform, CameraWhite};
use crate::{CoreError, DecodedRaw, ImageMetadata, Result};

/// SHA-256 of the complete standalone DCP. Catalog IDs are strictly canonical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProfileId([u8; 32]);

impl ProfileId {
    pub fn from_sha256(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for ProfileId {
    type Err = &'static str;
    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        const INVALID: &str = "expected a 64-character lowercase camera profile ID";
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(INVALID);
        }
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| INVALID)?;
        }
        Ok(Self(bytes))
    }
}

impl TryFrom<String> for ProfileId {
    type Error = &'static str;
    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<ProfileId> for String {
    fn from(value: ProfileId) -> Self {
        value.to_string()
    }
}

/// Peak-normalized camera gains and the model anchor used for relative WB edits.
#[derive(Debug, Clone)]
pub(crate) struct NormalizedWhite {
    pub gains: [f32; 3],
    pub estimate: (f32, f32),
}

impl NormalizedWhite {
    pub(crate) fn new(gains: [f32; 3], metadata: &ImageMetadata) -> Self {
        Self {
            gains,
            estimate: crate::color::estimate_temp_tint(&metadata.color_matrix, gains),
        }
    }
}

/// Immutable per-RAW snapshot. Share it across renders of the same decoded file.
/// The outer storage layer verifies the file digest before constructing this.
#[derive(Debug)]
pub struct ResolvedProfile {
    id: ProfileId,
    profile: CameraProfile,
    input: CameraInput,
    metadata: ImageMetadata,
    pub(crate) short_white: Option<NormalizedWhite>,
    pub(crate) xy_white: Option<NormalizedWhite>,
}

impl ResolvedProfile {
    /// The caller supplies a verified profile and characterization from the
    /// same source as `raw`. These are retained separately from saved edits.
    pub fn new(
        id: ProfileId,
        profile: CameraProfile,
        input: CameraInput,
        raw: &DecodedRaw,
    ) -> Result<Self> {
        if input.baseline_exposure != raw.dng_baseline_ev {
            return Err(CoreError::Profile(
                "The source exposure changed. Reload the photo.".into(),
            ));
        }
        let transform = profile.transform(&input)?;
        // XY describes the illuminant. Keep the slider and picker reference
        // while anchoring the actual gains in this profile's interpolated
        // matrix and per-camera calibration.
        let xy_white = matches!(input.white, CameraWhite::Xy(_)).then(|| NormalizedWhite {
            gains: transform.neutral.map(f32::recip),
            estimate: raw.as_shot_temp_tint(),
        });
        let short_white = input
            .short_neutral_gains()
            .map(|gains| NormalizedWhite::new(gains, &raw.metadata));
        Ok(Self {
            id,
            profile,
            input,
            metadata: raw.metadata.clone(),
            short_white,
            xy_white,
        })
    }

    pub fn id(&self) -> ProfileId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.profile.name
    }

    /// Access the camera's normalized as-shot gains without reopening the RAW.
    pub fn short_neutral_gains(&self) -> Option<[f32; 3]> {
        self.input.short_neutral_gains()
    }

    pub(crate) fn prepare(
        &self,
        id: ProfileId,
        raw: &DecodedRaw,
        custom_wb: Option<[f32; 3]>,
    ) -> Result<CameraTransform<'_>> {
        if self.id != id
            || self.metadata != raw.metadata
            || self.input.baseline_exposure != raw.dng_baseline_ev
        {
            return Err(CoreError::Profile(
                "Reload the selected profile for this photo.".into(),
            ));
        }
        let mut input = self.input.clone();
        if let Some(gains) = custom_wb {
            input.white = CameraWhite::Neutral(gains.map(f32::recip));
        }
        self.profile.transform(&input)
    }
}
