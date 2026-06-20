//! Catalog domain types: an [`Asset`] (a catalogued photo = pointer to the
//! original file + cached metadata + edits + cull state) and the culling
//! primitives (rating, flag, color label, tags, notes).

use std::path::PathBuf;

use rpe_core::{DevelopSettings, ImageMetadata};
use serde::{Deserialize, Serialize};

/// Stable identifier of an asset within a catalog (SQLite rowid).
pub type AssetId = i64;

/// Lightroom-style pick/reject flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Flag {
    Unflagged,
    Pick,
    Reject,
}

impl Default for Flag {
    fn default() -> Self {
        Flag::Unflagged
    }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorLabel {
    None,
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl Default for ColorLabel {
    fn default() -> Self {
        ColorLabel::None
    }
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
    pub filename: String,
    /// Content hash (for duplicate detection across moves/renames).
    pub content_hash: String,
    pub file_size: u64,
    /// When this asset was imported into the catalog (RFC3339).
    pub imported_at: String,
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
}
