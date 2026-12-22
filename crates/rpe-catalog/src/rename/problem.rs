//! Why a photo kept its name, in words for the person renaming it.
use crate::file_ops::RenameError;
use std::path::{Path, PathBuf};

/// A photo that kept its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub path: PathBuf,
    pub problem: Problem,
}

/// Files are named without their folder.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error(r#"Enter a valid filename without the extension. Leave out \ / : * ? " < > | and a period at the end."#)]
    InvalidName,
    #[error("{0} is not in the catalog.")]
    NotInCatalog(String),
    #[error("{0} was given two different names.")]
    TwoNames(String),
    #[error("{0} was not found. It may have been moved, renamed or deleted.")]
    Missing(String),
    #[error("The folder with {0} is not available. Connect the drive and try again.")]
    Unreachable(String),
    #[error("{0} already exists in this folder.")]
    NameTaken(String),
    #[error("Another photo in the catalog uses the name {0}.")]
    CatalogConflict(String),
    #[error("Several photos would be named {0}. Give each photo its own name.")]
    DuplicateName(String),
    #[error("{sidecar} could belong to {photo} too. Move or rename {photo} first.")]
    SidecarShared { sidecar: String, photo: String },
    #[error("Several XMP files match {0}. Keep one and try again.")]
    SidecarAmbiguous(String),
    #[error("{0} already exists and could be mistaken for this photo's edits.")]
    SidecarTaken(String),
    #[error("{0} changed since import. It may be a different photo.")]
    ChangedSinceImport(String),
    #[error("{0} was replaced by a different file after the rename.")]
    ChangedSinceRename(String),
    #[error("{0} changed while it was being renamed. Try again.")]
    ChangedMeanwhile(String),
    #[error("{0} is open in another application. Close it there and try again.")]
    InUse(String),
    #[error("The drive with {0} cannot rename files without a risk of replacing another file.")]
    Unsupported(String),
    #[error("An earlier rename of {0} is unfinished.")]
    Unfinished(String),
    #[error("The record of an unfinished rename could not be read: {0}")]
    UnreadableRecord(String),
    #[error("{0}")]
    Failed(String),
}

impl Problem {
    /// Whether the same rename may work later without any other change.
    pub fn is_temporary(&self) -> bool {
        matches!(
            self,
            Self::InUse(_) | Self::Unreachable(_) | Self::Unfinished(_)
        )
    }

    pub(super) fn from_rename(error: RenameError) -> Self {
        match error {
            RenameError::DestinationExists { path } => Self::NameTaken(name(&path)),
            RenameError::SourceMissing { path } => Self::Missing(name(&path)),
            RenameError::InUse { path, .. } => Self::InUse(name(&path)),
            RenameError::Unsupported { path, .. } => Self::Unsupported(name(&path)),
            other => Self::Failed(other.to_string()),
        }
    }
}

impl From<rusqlite::Error> for Problem {
    fn from(error: rusqlite::Error) -> Self {
        Self::Failed(format!("The catalog could not be updated: {error}"))
    }
}

pub(super) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Accept only names that work on both Windows and macOS, because photos move
/// between them on external drives.
pub(super) fn valid_stem(stem: &str) -> Result<&str, Problem> {
    let stem = stem.trim();
    if stem.is_empty()
        || stem.ends_with('.')
        || is_device(stem)
        || stem.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || stem.chars().any(char::is_control)
    {
        return Err(Problem::InvalidName);
    }
    Ok(stem)
}

/// Windows reserves these names even with an extension.
fn is_device(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or_default().trim_end();
    let base = base.to_uppercase();
    let numbered = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
    numbered || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
}

#[test]
fn stems_must_work_on_every_platform() {
    for good in [
        "Beach",
        " trimmed ",
        "写真",
        "a.b",
        "COM",
        "COM0",
        "Console",
        "é",
    ] {
        assert_eq!(valid_stem(good), Ok(good.trim()), "{good}");
    }
    for bad in [
        "", " ", ".", "..", "a.", "../a", r"a\b", "a:b", "a?", "nul", "Con.1", "com1", "LPT9.x",
        "a\nb",
    ] {
        assert_eq!(valid_stem(bad), Err(Problem::InvalidName), "{bad}");
    }
}
