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
    pub develop: DevelopSettings,
    pub cull: CullState,

    /// True if the original file was not found at last check.
    pub missing: bool,
}

impl Asset {
    /// Whether this asset carries any develop edits.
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
