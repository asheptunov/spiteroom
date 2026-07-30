//! Versioned, renderer-independent Develop preset format.
//!
//! Presets intentionally cover only the reusable *look* fields in
//! [`DevelopSettings`]. Photo-specific geometry (crop/orientation) and masks
//! are excluded and preserved when a preset is applied.

use serde::{Deserialize, Serialize};

use crate::{develop::DEVELOP_SCHEMA_VERSION, DevelopSettings, Profile};

/// Current native Develop preset schema.
pub const DEVELOP_PRESET_SCHEMA_VERSION: u32 = 1;

/// The part of [`DevelopSettings`] a preset is allowed to replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevelopPresetScope {
    /// Profile, white balance, global tone/color, Color Grading, sharpening,
    /// and noise reduction. Crop, orientation, and masks are preserved.
    GlobalAdjustments,
}

/// Whether a preset ships with RawPhotoEditor or belongs to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetOrigin {
    BuiltIn,
    User,
}

/// Auditable origin and redistribution information carried by every preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetProvenance {
    pub origin: PresetOrigin,
    pub author: String,
    pub source: Option<String>,
    pub license: String,
}

/// Explicitly scoped preset payload.
///
/// Reusing [`DevelopSettings`] keeps the look model forward-compatible with
/// the renderer while validation guarantees that photo-specific fields never
/// sneak into a reusable preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevelopPresetPayload {
    pub scope: DevelopPresetScope,
    pub settings: DevelopSettings,
}

impl DevelopPresetPayload {
    /// Capture the reusable global look from complete photo settings.
    pub fn from_settings(settings: &DevelopSettings) -> Self {
        let mut settings = settings.clone();
        settings.crop = None;
        settings.orientation = None;
        settings.masks.clear();
        Self {
            scope: DevelopPresetScope::GlobalAdjustments,
            settings,
        }
    }

    /// Replace every field in this payload's declared scope while preserving
    /// per-photo geometry and masks.
    pub fn apply_to(&self, target: &mut DevelopSettings) {
        let crop = target.crop;
        let orientation = target.orientation;
        let masks = std::mem::take(&mut target.masks);
        *target = self.settings.clone();
        target.crop = crop;
        target.orientation = orientation;
        target.masks = masks;
    }

    fn validate(&self) -> Result<(), String> {
        if self.settings.version != DEVELOP_SCHEMA_VERSION {
            return Err(format!(
                "unsupported Develop settings version {}; expected {}",
                self.settings.version, DEVELOP_SCHEMA_VERSION
            ));
        }
        if self.settings.crop.is_some()
            || self.settings.orientation.is_some()
            || !self.settings.masks.is_empty()
        {
            return Err(
                "global_adjustments presets cannot contain crop, orientation, or masks".to_string(),
            );
        }
        Ok(())
    }
}

/// One portable native Develop preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevelopPreset {
    pub schema_version: u32,
    pub name: String,
    pub provenance: PresetProvenance,
    pub payload: DevelopPresetPayload,
}

impl DevelopPreset {
    pub fn user(name: impl Into<String>, settings: &DevelopSettings) -> Self {
        Self {
            schema_version: DEVELOP_PRESET_SCHEMA_VERSION,
            name: name.into(),
            provenance: PresetProvenance {
                origin: PresetOrigin::User,
                author: "User".to_string(),
                source: None,
                license: "User-owned; redistribution not granted".to_string(),
            },
            payload: DevelopPresetPayload::from_settings(settings),
        }
    }

    /// Original presets authored for RawPhotoEditor. Their provenance is
    /// explicit so no third-party preset pack is silently redistributed.
    pub fn built_ins() -> Vec<Self> {
        let built_in = |name: &str, settings: DevelopSettings| Self {
            schema_version: DEVELOP_PRESET_SCHEMA_VERSION,
            name: name.to_string(),
            provenance: PresetProvenance {
                origin: PresetOrigin::BuiltIn,
                author: "RawPhotoEditor contributors".to_string(),
                source: Some("https://github.com/asheptunov/raw-photo-editor".to_string()),
                license: "MIT".to_string(),
            },
            payload: DevelopPresetPayload::from_settings(&settings),
        };

        vec![
            built_in("Neutral", DevelopSettings::default()),
            built_in(
                "Vivid Color",
                DevelopSettings {
                    contrast: 15.0,
                    vibrance: 25.0,
                    saturation: 5.0,
                    ..DevelopSettings::default()
                },
            ),
            built_in(
                "Soft Monochrome",
                DevelopSettings {
                    profile: Profile::Monochrome,
                    contrast: -5.0,
                    highlights: -20.0,
                    shadows: 20.0,
                    ..DevelopSettings::default()
                },
            ),
        ]
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != DEVELOP_PRESET_SCHEMA_VERSION {
            return Err(format!(
                "unsupported preset schema {}; expected {}",
                self.schema_version, DEVELOP_PRESET_SCHEMA_VERSION
            ));
        }
        if self.name.trim().is_empty() {
            return Err("preset name cannot be empty".to_string());
        }
        if self.name != self.name.trim() {
            return Err("preset name cannot start or end with whitespace".to_string());
        }
        if self.provenance.author.trim().is_empty() {
            return Err("preset provenance author cannot be empty".to_string());
        }
        if self.provenance.license.trim().is_empty() {
            return Err("preset provenance license cannot be empty".to_string());
        }
        if self.provenance.origin == PresetOrigin::BuiltIn
            && self
                .provenance
                .source
                .as_deref()
                .is_none_or(|source| source.trim().is_empty())
        {
            return Err("built-in preset provenance requires a source".to_string());
        }
        self.payload.validate()
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|error| error.to_string())
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let preset: Self =
            serde_json::from_str(text).map_err(|error| format!("invalid preset JSON: {error}"))?;
        preset.validate()?;
        Ok(preset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Crop, Mask, MaskGeometry, Orientation};

    #[test]
    fn develop_preset_round_trip_keeps_scope_and_provenance() {
        let settings = DevelopSettings {
            exposure: 1.25,
            contrast: 12.0,
            crop: Some(Crop::default()),
            orientation: Some(Orientation::Rotate90),
            masks: vec![Mask::from_geometry(MaskGeometry::Brush {
                strokes: Vec::new(),
            })],
            ..DevelopSettings::default()
        };
        let preset = DevelopPreset::user("My look", &settings);
        let decoded = DevelopPreset::from_json(&preset.to_json().unwrap()).unwrap();

        assert_eq!(decoded, preset);
        assert_eq!(decoded.provenance.origin, PresetOrigin::User);
        assert_eq!(decoded.payload.settings.exposure, 1.25);
        assert_eq!(decoded.payload.settings.crop, None);
        assert_eq!(decoded.payload.settings.orientation, None);
        assert!(decoded.payload.settings.masks.is_empty());
    }

    #[test]
    fn develop_preset_apply_resets_its_scope_and_preserves_photo_specific_state() {
        let crop = Crop::default();
        let mask = Mask::from_geometry(MaskGeometry::Brush {
            strokes: Vec::new(),
        });
        let mut target = DevelopSettings {
            exposure: 3.0,
            contrast: 80.0,
            crop: Some(crop),
            orientation: Some(Orientation::Rotate270),
            masks: vec![mask.clone()],
            ..DevelopSettings::default()
        };
        let preset = DevelopPreset::user(
            "Scoped",
            &DevelopSettings {
                exposure: 1.0,
                ..DevelopSettings::default()
            },
        );

        preset.payload.apply_to(&mut target);

        assert_eq!(target.exposure, 1.0);
        assert_eq!(
            target.contrast, 0.0,
            "preset fields replace/reset the declared scope"
        );
        assert_eq!(target.crop, Some(crop));
        assert_eq!(target.orientation, Some(Orientation::Rotate270));
        assert_eq!(target.masks, vec![mask]);
    }

    #[test]
    fn develop_preset_rejects_malformed_unsupported_and_out_of_scope_data() {
        let malformed = r#"{"schema_version":1,"name":"Broken"}"#;
        assert!(DevelopPreset::from_json(malformed)
            .unwrap_err()
            .contains("invalid preset JSON"));

        let mut unsupported = DevelopPreset::user("Future", &DevelopSettings::default());
        unsupported.schema_version = DEVELOP_PRESET_SCHEMA_VERSION + 1;
        assert!(unsupported
            .validate()
            .unwrap_err()
            .contains("unsupported preset schema"));

        let mut out_of_scope = DevelopPreset::user("Crop leak", &DevelopSettings::default());
        out_of_scope.payload.settings.crop = Some(Crop::default());
        assert!(out_of_scope
            .validate()
            .unwrap_err()
            .contains("cannot contain crop"));
    }

    #[test]
    fn develop_preset_built_ins_have_redistribution_provenance() {
        for preset in DevelopPreset::built_ins() {
            preset.validate().unwrap();
            assert_eq!(preset.provenance.origin, PresetOrigin::BuiltIn);
            assert!(preset.provenance.source.is_some());
            assert!(!preset.provenance.license.is_empty());
        }
    }
}
