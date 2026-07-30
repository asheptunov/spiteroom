//! Catalog domain types: an [`Asset`] (a catalogued photo = pointer to the
//! original file + cached metadata + edits + cull state) and the culling
//! primitives (rating, flag, color label, tags, notes).

use std::path::PathBuf;

use rpe_core::{DevelopSettings, ImageMetadata};
use serde::{Deserialize, Serialize};

/// Stable identifier of an asset within a catalog (SQLite rowid).
pub type AssetId = i64;

/// Stable identifier of an import event within a catalog (SQLite rowid).
pub type ImportId = i64;

/// Stable identifier of one Develop version within a catalog.
pub type DevelopVersionId = i64;

/// Stable identifier of one durable Develop History entry.
pub type DevelopHistoryId = i64;

/// Stable identifier of one named Develop snapshot within a catalog.
pub type DevelopSnapshotId = i64;

/// The state from which a named Develop snapshot is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSource {
    Current,
    History(DevelopHistoryId),
}

/// Which photo-specific parts accompany the source photo's global Develop
/// settings in an explicit selection-wide apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DevelopBatchScope {
    /// Copy crop and orientation instead of preserving each target's framing.
    pub include_geometry: bool,
    /// Copy local masks instead of preserving each target's masks.
    pub include_masks: bool,
}

impl DevelopBatchScope {
    /// Apply the source recipe to one target while preserving every
    /// photo-specific category the user did not explicitly opt into.
    pub fn apply(self, source: &DevelopSettings, target: &mut DevelopSettings) {
        let geometry = (!self.include_geometry).then_some((target.crop, target.orientation));
        let masks = (!self.include_masks).then(|| target.masks.clone());
        *target = source.clone();
        if let Some((crop, orientation)) = geometry {
            target.crop = crop;
            target.orientation = orientation;
        }
        if let Some(masks) = masks {
            target.masks = masks;
        }
    }
}

/// The settled user action that produced a durable Develop state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevelopAction {
    Auto,
    Crop,
    RotateLeft,
    RotateRight,
    Mirror,
    Mask,
    ApplyBatch,
    Reset,
    Undo,
    Redo,
    RestoreHistory(DevelopHistoryId),
    ExternalUpdate,
}

/// One named Develop version. Every asset has exactly one non-deletable
/// Primary version (`is_primary`, `ordinal` 1) plus zero or more alternatives,
/// each independently editable (#276). Display order is Primary first, then
/// alternatives by `ordinal` ascending — ordinals are assigned monotonically
/// per asset and are never reused, even after a version is deleted.
#[derive(Debug, Clone, PartialEq)]
pub struct DevelopVersion {
    pub id: DevelopVersionId,
    pub asset_id: AssetId,
    /// Stable creation order within the asset; 1 for Primary. Immutable and
    /// never reused, including after this version is deleted.
    pub ordinal: i64,
    pub name: String,
    pub is_primary: bool,
    pub develop: DevelopSettings,
}

/// A compact view of an asset's version set, attached to [`Asset`] so a caller
/// (CLI, GUI) can show version info without a second round-trip: which version
/// is currently selected, and how many versions exist in total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionSummary {
    pub active_version_id: DevelopVersionId,
    pub active_version_name: String,
    pub active_is_primary: bool,
    /// Immutable ordinal of the active version; 1 for Primary.
    pub active_ordinal: i64,
    /// Total number of versions (Primary + alternatives) for this asset. Always
    /// >= 1.
    pub version_count: usize,
}

/// One immutable, complete Develop state in the durable History timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct DevelopHistoryEntry {
    pub id: DevelopHistoryId,
    pub version_id: DevelopVersionId,
    pub created_at: String,
    pub action_key: String,
    pub label: String,
    pub develop: DevelopSettings,
    pub source_history_id: Option<DevelopHistoryId>,
}

/// Progress passed to a controllable selection-wide Develop transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevelopBatchProgress {
    pub completed: usize,
    pub total: usize,
    pub asset_id: AssetId,
}

/// Whether a selection-wide Develop transaction should continue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevelopBatchControl {
    Continue,
    Cancel,
}

/// Committed outcome of one selection-wide Develop transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct DevelopBatchReport {
    pub total: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub history: Vec<DevelopHistoryEntry>,
}

/// One immutable Develop state with a mutable display name.
#[derive(Debug, Clone, PartialEq)]
pub struct DevelopSnapshot {
    pub id: DevelopSnapshotId,
    pub version_id: DevelopVersionId,
    pub name: String,
    pub created_at: String,
    pub develop: DevelopSettings,
    pub source_history_id: Option<DevelopHistoryId>,
}

impl DevelopAction {
    pub(crate) fn describe(
        self,
        previous: &DevelopSettings,
        current: &DevelopSettings,
    ) -> (&'static str, String) {
        let (key, label) = match self {
            Self::Auto => return describe_auto(previous, current),
            Self::Crop => ("crop", "Crop adjusted"),
            Self::RotateLeft => ("rotate_left", "Rotated left"),
            Self::RotateRight => ("rotate_right", "Rotated right"),
            Self::Mirror => ("mirror", "Mirrored photo"),
            Self::ApplyBatch => ("apply_batch", "Applied Develop settings from selection"),
            Self::Reset => ("reset", "Develop settings reset"),
            Self::Undo => ("undo", "Undo"),
            Self::Redo => ("redo", "Redo"),
            Self::RestoreHistory(_) => ("restore_history", "Restored History state"),
            Self::ExternalUpdate => ("external_update", "Develop settings updated"),
            Self::Mask => {
                let label = match current.masks.len().cmp(&previous.masks.len()) {
                    std::cmp::Ordering::Greater => "Added mask",
                    std::cmp::Ordering::Less => "Removed mask",
                    std::cmp::Ordering::Equal => "Mask adjusted",
                };
                ("mask", label)
            }
        };
        (key, label.to_string())
    }
}

fn describe_auto(previous: &DevelopSettings, current: &DevelopSettings) -> (&'static str, String) {
    let mut changes: Vec<(&'static str, String)> = Vec::new();

    if previous.profile != current.profile {
        changes.push((
            "profile",
            format!("Profile changed to {}", current.profile.name()),
        ));
    }
    if previous.white_balance != current.white_balance {
        use rpe_core::WhiteBalance;
        let label = match (previous.white_balance, current.white_balance) {
            (
                WhiteBalance::Custom {
                    temperature: old_temperature,
                    tint: old_tint,
                },
                WhiteBalance::Custom { temperature, tint },
            ) if old_tint == tint && old_temperature != temperature => {
                format!("Temperature {}", format_number(temperature))
            }
            (
                WhiteBalance::Custom {
                    temperature: old_temperature,
                    tint: old_tint,
                },
                WhiteBalance::Custom { temperature, tint },
            ) if old_temperature == temperature && old_tint != tint => {
                format!("Tint {}", format_signed(tint))
            }
            _ => "White balance changed".to_string(),
        };
        changes.push(("white_balance", label));
    }

    macro_rules! float_change {
        ($key:literal, $name:literal, $field:ident) => {
            if previous.$field != current.$field {
                changes.push(($key, format!("{} {}", $name, format_signed(current.$field))));
            }
        };
    }
    float_change!("exposure", "Exposure", exposure);
    float_change!("contrast", "Contrast", contrast);
    float_change!("highlights", "Highlights", highlights);
    float_change!("shadows", "Shadows", shadows);
    float_change!("whites", "Whites", whites);
    float_change!("blacks", "Blacks", blacks);
    float_change!("vibrance", "Vibrance", vibrance);
    float_change!("saturation", "Saturation", saturation);
    float_change!("dehaze", "Dehaze", dehaze);
    float_change!("color_noise_reduction", "Color Noise Reduction", color_nr);
    float_change!(
        "luminance_noise_reduction",
        "Luminance Noise Reduction",
        luma_nr
    );

    macro_rules! sharpen_change {
        ($key:literal, $name:literal, $field:ident) => {
            if previous.sharpen.$field != current.sharpen.$field {
                changes.push((
                    $key,
                    format!("{} {}", $name, format_signed(current.sharpen.$field)),
                ));
            }
        };
    }
    sharpen_change!("sharpen_amount", "Sharpening Amount", amount);
    sharpen_change!("sharpen_radius", "Sharpening Radius", radius);
    sharpen_change!("sharpen_detail", "Sharpening Detail", detail);
    sharpen_change!("sharpen_masking", "Sharpening Masking", masking);

    macro_rules! grade_change {
        ($key:literal, $name:literal, $wheel:ident, $field:ident) => {
            if previous.color_grade.$wheel.$field != current.color_grade.$wheel.$field {
                changes.push((
                    $key,
                    format!(
                        "{} {}",
                        $name,
                        format_signed(current.color_grade.$wheel.$field)
                    ),
                ));
            }
        };
    }
    grade_change!("grade_shadows_hue", "Grade Shadows Hue", shadows, hue);
    grade_change!(
        "grade_shadows_sat",
        "Grade Shadows Saturation",
        shadows,
        sat
    );
    grade_change!(
        "grade_shadows_luma",
        "Grade Shadows Luminance",
        shadows,
        luma
    );
    grade_change!("grade_midtones_hue", "Grade Midtones Hue", midtones, hue);
    grade_change!(
        "grade_midtones_sat",
        "Grade Midtones Saturation",
        midtones,
        sat
    );
    grade_change!(
        "grade_midtones_luma",
        "Grade Midtones Luminance",
        midtones,
        luma
    );
    grade_change!(
        "grade_highlights_hue",
        "Grade Highlights Hue",
        highlights,
        hue
    );
    grade_change!(
        "grade_highlights_sat",
        "Grade Highlights Saturation",
        highlights,
        sat
    );
    grade_change!(
        "grade_highlights_luma",
        "Grade Highlights Luminance",
        highlights,
        luma
    );
    grade_change!("grade_global_hue", "Grade Global Hue", global, hue);
    grade_change!("grade_global_sat", "Grade Global Saturation", global, sat);
    grade_change!("grade_global_luma", "Grade Global Luminance", global, luma);
    if previous.color_grade.blending != current.color_grade.blending {
        changes.push((
            "grade_blending",
            format!(
                "Grade Blending {}",
                format_signed(current.color_grade.blending)
            ),
        ));
    }
    if previous.color_grade.balance != current.color_grade.balance {
        changes.push((
            "grade_balance",
            format!(
                "Grade Balance {}",
                format_signed(current.color_grade.balance)
            ),
        ));
    }

    if previous.crop != current.crop {
        changes.push(("crop", "Crop adjusted".to_string()));
    }
    if previous.orientation != current.orientation {
        changes.push(("orientation", "Orientation changed".to_string()));
    }
    if previous.masks != current.masks {
        changes.push(("mask", "Mask adjusted".to_string()));
    }

    if changes.len() == 1 {
        changes.pop().expect("one change")
    } else {
        (
            "develop_adjustments",
            "Develop adjustments changed".to_string(),
        )
    }
}

fn format_signed(value: f32) -> String {
    if value > 0.0 {
        format!("+{}", format_number(value))
    } else {
        format_number(value)
    }
}

fn format_number(value: f32) -> String {
    let mut value = format!("{value:.2}");
    while value.contains('.') && value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.pop();
    }
    value
}

/// Lightroom-style pick/reject flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Flag {
    #[default]
    Unflagged,
    Pick,
    Reject,
}

impl Flag {
    pub fn as_i64(self) -> i64 {
        match self {
            Flag::Reject => -1,
            Flag::Unflagged => 0,
            Flag::Pick => 1,
        }
    }

    pub fn from_i64(v: i64) -> Self {
        match v {
            -1 => Flag::Reject,
            1 => Flag::Pick,
            _ => Flag::Unflagged,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "pick" | "p" => Some(Flag::Pick),
            "reject" | "r" | "x" => Some(Flag::Reject),
            "none" | "unflag" | "unflagged" => Some(Flag::Unflagged),
            _ => None,
        }
    }
}

/// Color label (Lightroom's five plus none).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ColorLabel {
    #[default]
    None,
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ColorLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            ColorLabel::None => "none",
            ColorLabel::Red => "red",
            ColorLabel::Yellow => "yellow",
            ColorLabel::Green => "green",
            ColorLabel::Blue => "blue",
            ColorLabel::Purple => "purple",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "none" | "" => Some(ColorLabel::None),
            "red" => Some(ColorLabel::Red),
            "yellow" => Some(ColorLabel::Yellow),
            "green" => Some(ColorLabel::Green),
            "blue" => Some(ColorLabel::Blue),
            "purple" => Some(ColorLabel::Purple),
            _ => None,
        }
    }
}

/// All culling/organization state attached to an asset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CullState {
    /// Star rating 0..=5.
    pub rating: u8,
    pub flag: Flag,
    pub label: ColorLabel,
    pub tags: Vec<String>,
    pub notes: Option<String>,
}

/// A catalogued photo. The original file is never modified; everything here is
/// either cached from the file (metadata) or our own non-destructive state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: AssetId,
    /// Absolute path to the original RAW file.
    pub path: PathBuf,
    /// 0-based frame within that file. 0 for ordinary RAWs; frames of a roll
    /// file (burst CR3) are separate assets sharing one path (and hash).
    /// Defaults to 0 when deserializing pre-roll snapshots.
    #[serde(default)]
    pub frame_index: u32,
    pub filename: String,
    /// Content hash (for duplicate detection across moves/renames).
    pub content_hash: String,
    pub file_size: u64,
    /// When this asset was imported into the catalog (RFC3339).
    pub imported_at: String,
    /// The import run that catalogued this asset, if tracked. `None` for
    /// assets from catalogs that predate import tracking (the "(untracked)"
    /// fallback group) or imported via a call site with no single source.
    #[serde(default)]
    pub import_id: Option<ImportId>,
    /// Capture time parsed from metadata (RFC3339-ish, no tz), if available.
    pub captured_at: Option<String>,

    pub metadata: ImageMetadata,
    /// The *selected* version's Develop state (Primary unless the user has
    /// switched to an alternative; see [`Self::versions`]). Previously always
    /// the Primary version's state before #276 introduced alternatives.
    pub develop: DevelopSettings,
    pub cull: CullState,

    /// True if the original file was not found at last check.
    pub missing: bool,

    /// Which Develop version is currently selected for this photo, and how
    /// many versions it has in total (#276).
    pub versions: VersionSummary,

    /// True when the asset is hidden from the library (issue #231's
    /// non-destructive "Remove folder from catalog"): the row and its
    /// `develop` state are kept intact, but [`crate::Catalog::all_assets`]
    /// excludes it. Re-importing a matching file un-hides it instead of
    /// duplicating. Defaults to `false` when deserializing pre-#231 state.
    #[serde(default)]
    pub hidden: bool,
}

impl Asset {
    /// Whether the *selected* version carries any develop edits (see
    /// [`Self::develop`]).
    pub fn is_edited(&self) -> bool {
        !self.develop.is_identity()
    }

    /// Name to show in lists: the filename, disambiguated with the frame index
    /// for non-first frames of a roll (filename alone is no longer unique).
    pub fn display_name(&self) -> String {
        if self.frame_index == 0 {
            self.filename.clone()
        } else {
            format!("{}#{}", self.filename, self.frame_index)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_core::{Crop, Mask, MaskGeometry, Orientation, Profile, WhiteBalance};

    #[test]
    fn explicit_actions_have_stable_truthful_labels() {
        let previous = DevelopSettings::default();
        let current = DevelopSettings {
            exposure: 1.0,
            ..Default::default()
        };
        let cases = [
            (DevelopAction::Crop, "crop", "Crop adjusted"),
            (DevelopAction::RotateLeft, "rotate_left", "Rotated left"),
            (DevelopAction::RotateRight, "rotate_right", "Rotated right"),
            (DevelopAction::Mirror, "mirror", "Mirrored photo"),
            (
                DevelopAction::ApplyBatch,
                "apply_batch",
                "Applied Develop settings from selection",
            ),
            (DevelopAction::Reset, "reset", "Develop settings reset"),
            (DevelopAction::Undo, "undo", "Undo"),
            (DevelopAction::Redo, "redo", "Redo"),
            (
                DevelopAction::RestoreHistory(7),
                "restore_history",
                "Restored History state",
            ),
            (
                DevelopAction::ExternalUpdate,
                "external_update",
                "Develop settings updated",
            ),
        ];
        for (action, key, label) in cases {
            assert_eq!(
                action.describe(&previous, &current),
                (key, label.to_string())
            );
        }

        assert_eq!(
            DevelopAction::Mask.describe(&previous, &current),
            ("mask", "Mask adjusted".to_string())
        );
        let with_mask = DevelopSettings {
            masks: vec![Mask::from_geometry(MaskGeometry::Brush { strokes: vec![] })],
            ..Default::default()
        };
        assert_eq!(
            DevelopAction::Mask.describe(&previous, &with_mask).1,
            "Added mask"
        );
        assert_eq!(
            DevelopAction::Mask.describe(&with_mask, &previous).1,
            "Removed mask"
        );
    }

    #[test]
    fn batch_scope_preserves_unchecked_photo_specific_categories() {
        let source_mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.1, 0.2],
            end: [0.8, 0.9],
        });
        let target_mask = Mask::from_geometry(MaskGeometry::Radial {
            center: [0.5, 0.5],
            radius: [0.3, 0.2],
            feather: 0.4,
            angle: 8.0,
        });
        let source = DevelopSettings {
            exposure: 1.5,
            crop: Some(Crop {
                x: 0.1,
                y: 0.1,
                width: 0.7,
                height: 0.7,
                angle: 1.0,
            }),
            orientation: Some(Orientation::Rotate90),
            masks: vec![source_mask.clone()],
            ..Default::default()
        };
        let target_crop = Crop {
            x: 0.2,
            y: 0.2,
            width: 0.6,
            height: 0.6,
            angle: -2.0,
        };
        let mut target = DevelopSettings {
            contrast: 30.0,
            crop: Some(target_crop),
            orientation: Some(Orientation::Rotate270),
            masks: vec![target_mask.clone()],
            ..Default::default()
        };

        DevelopBatchScope::default().apply(&source, &mut target);
        assert_eq!(target.exposure, 1.5);
        assert_eq!(target.contrast, 0.0);
        assert_eq!(target.crop, Some(target_crop));
        assert_eq!(target.orientation, Some(Orientation::Rotate270));
        assert_eq!(target.masks, vec![target_mask]);

        DevelopBatchScope {
            include_geometry: true,
            include_masks: true,
        }
        .apply(&source, &mut target);
        assert_eq!(target.crop, source.crop);
        assert_eq!(target.orientation, source.orientation);
        assert_eq!(target.masks, vec![source_mask]);
    }

    #[test]
    fn auto_labels_every_single_field_and_uses_generic_for_compound_changes() {
        type Mutator = fn(&mut DevelopSettings);
        let numeric: [(&str, Mutator); 29] = [
            ("exposure", |s| s.exposure = 1.25),
            ("contrast", |s| s.contrast = 1.0),
            ("highlights", |s| s.highlights = 1.0),
            ("shadows", |s| s.shadows = 1.0),
            ("whites", |s| s.whites = 1.0),
            ("blacks", |s| s.blacks = 1.0),
            ("vibrance", |s| s.vibrance = 1.0),
            ("saturation", |s| s.saturation = 1.0),
            ("dehaze", |s| s.dehaze = 1.0),
            ("color_noise_reduction", |s| s.color_nr = 1.0),
            ("luminance_noise_reduction", |s| s.luma_nr = 1.0),
            ("sharpen_amount", |s| s.sharpen.amount = 1.0),
            ("sharpen_radius", |s| s.sharpen.radius = 2.0),
            ("sharpen_detail", |s| s.sharpen.detail = 1.0),
            ("sharpen_masking", |s| s.sharpen.masking = 1.0),
            ("grade_shadows_hue", |s| s.color_grade.shadows.hue = 1.0),
            ("grade_shadows_sat", |s| s.color_grade.shadows.sat = 1.0),
            ("grade_shadows_luma", |s| s.color_grade.shadows.luma = 1.0),
            ("grade_midtones_hue", |s| s.color_grade.midtones.hue = 1.0),
            ("grade_midtones_sat", |s| s.color_grade.midtones.sat = 1.0),
            ("grade_midtones_luma", |s| s.color_grade.midtones.luma = 1.0),
            ("grade_highlights_hue", |s| {
                s.color_grade.highlights.hue = 1.0
            }),
            ("grade_highlights_sat", |s| {
                s.color_grade.highlights.sat = 1.0
            }),
            ("grade_highlights_luma", |s| {
                s.color_grade.highlights.luma = 1.0
            }),
            ("grade_global_hue", |s| s.color_grade.global.hue = 1.0),
            ("grade_global_sat", |s| s.color_grade.global.sat = 1.0),
            ("grade_global_luma", |s| s.color_grade.global.luma = 1.0),
            ("grade_blending", |s| s.color_grade.blending = 1.0),
            ("grade_balance", |s| s.color_grade.balance = 1.0),
        ];
        for (key, mutate) in numeric {
            let previous = DevelopSettings::default();
            let mut current = previous.clone();
            mutate(&mut current);
            assert_eq!(DevelopAction::Auto.describe(&previous, &current).0, key);
        }

        let previous = DevelopSettings::default();
        let profile = DevelopSettings {
            profile: Profile::Monochrome,
            ..previous.clone()
        };
        assert_eq!(
            DevelopAction::Auto.describe(&previous, &profile).0,
            "profile"
        );

        let custom = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 5_000.0,
                tint: 2.0,
            },
            ..previous.clone()
        };
        assert_eq!(
            DevelopAction::Auto.describe(&previous, &custom),
            ("white_balance", "White balance changed".to_string())
        );
        let warmer = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 5_100.0,
                tint: 2.0,
            },
            ..custom.clone()
        };
        assert_eq!(
            DevelopAction::Auto.describe(&custom, &warmer).1,
            "Temperature 5100"
        );
        let tinted = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 5_000.0,
                tint: -1.25,
            },
            ..custom.clone()
        };
        assert_eq!(
            DevelopAction::Auto.describe(&custom, &tinted).1,
            "Tint -1.25"
        );

        let crop = DevelopSettings {
            crop: Some(Crop::default()),
            ..previous.clone()
        };
        assert_eq!(DevelopAction::Auto.describe(&previous, &crop).0, "crop");
        let oriented = DevelopSettings {
            orientation: Some(Orientation::Rotate90),
            ..previous.clone()
        };
        assert_eq!(
            DevelopAction::Auto.describe(&previous, &oriented).0,
            "orientation"
        );
        let masked = DevelopSettings {
            masks: vec![Mask::from_geometry(MaskGeometry::Brush { strokes: vec![] })],
            ..previous.clone()
        };
        assert_eq!(DevelopAction::Auto.describe(&previous, &masked).0, "mask");

        let compound = DevelopSettings {
            exposure: 1.0,
            contrast: 2.0,
            ..previous.clone()
        };
        assert_eq!(
            DevelopAction::Auto.describe(&previous, &compound),
            (
                "develop_adjustments",
                "Develop adjustments changed".to_string()
            )
        );
    }
}
