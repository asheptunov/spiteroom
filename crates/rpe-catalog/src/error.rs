use std::path::PathBuf;

use crate::integrity::IntegrityReport;

/// Errors from the catalog layer.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("core engine error: {0}")]
    Core(#[from] rpe_core::CoreError),

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Location(#[from] crate::organization::locations::Unavailable),

    #[error("asset not found: {0}")]
    AssetNotFound(i64),

    #[error("Develop version not found: {0}")]
    DevelopVersionNotFound(i64),

    #[error("Develop version {version_id} belongs to asset {actual_asset_id}, not asset {requested_asset_id}")]
    DevelopVersionAssetMismatch {
        version_id: i64,
        requested_asset_id: i64,
        actual_asset_id: i64,
    },

    #[error("the Primary Develop version cannot be deleted")]
    CannotDeletePrimaryVersion(i64),

    #[error("the final Develop version cannot be deleted")]
    CannotDeleteFinalDevelopVersion,

    #[error("a Primary replacement must be a different Develop version for the same asset")]
    InvalidPrimaryReplacement,

    #[error("Develop version {0} changed since the action was opened")]
    DevelopVersionChanged(i64),

    #[error(
        "asset {0} has no active Develop version mapping (catalog integrity fault; \
         run a deep integrity check)"
    )]
    NoActiveDevelopVersion(i64),

    #[error("photo or edit version changed while preparing the paste")]
    DevelopPasteChanged,

    #[error("Develop History entry not found: {0}")]
    DevelopHistoryNotFound(i64),

    #[error("History entry {history_id} belongs to version {actual_version_id}, not version {requested_version_id}")]
    DevelopHistoryVersionMismatch {
        history_id: i64,
        requested_version_id: i64,
        actual_version_id: i64,
    },

    #[error("Develop snapshot not found: {0}")]
    DevelopSnapshotNotFound(i64),

    #[error("snapshot source History entry {history_id} belongs to version {actual_version_id}, not version {requested_version_id}")]
    DevelopSnapshotHistoryVersionMismatch {
        history_id: i64,
        requested_version_id: i64,
        actual_version_id: i64,
    },

    #[error(
        "catalog schema version {0} is newer than this build supports (v{1}); \
         upgrade rpe to open this catalog, or restore an older backup from the \
         catalog's backups/ directory"
    )]
    SchemaTooNew(i32, i32),

    #[error("catalog format {0} is awaiting compatible desktop and iPad releases")]
    SchemaNotReleased(i32),

    #[error("catalog has no on-disk path; in-memory catalogs cannot be backed up")]
    NoBackupPath,

    #[error("catalog integrity check failed: {0:?}")]
    IntegrityFailed(IntegrityReport),

    /// An import failed, and some files it wrote could not be removed again.
    #[error(
        "{cause}. The import could not remove these unused files: {}",
        left_files(files)
    )]
    ImportLeftFiles {
        cause: Box<CatalogError>,
        files: Vec<(PathBuf, String)>,
    },

    #[error("tag name cannot be empty")]
    EmptyTagName,

    #[error("tag not found: {0}")]
    TagNotFound(String),

    #[error("more than one tag matches {0}; enter the exact spelling")]
    AmbiguousTagName(String),
}

fn left_files(files: &[(PathBuf, String)]) -> String {
    let line = |(path, reason): &(PathBuf, String)| format!("{} ({reason})", path.display());
    files.iter().map(line).collect::<Vec<_>>().join(", ")
}

pub type Result<T> = std::result::Result<T, CatalogError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_import_names_the_files_it_left() {
        let files = ["a.dng", "b.dng"].map(|f| (PathBuf::from(f), "locked".to_string()));
        let error = CatalogError::ImportLeftFiles {
            cause: Box::new(CatalogError::EmptyTagName),
            files: files.into(),
        };
        let text = error.to_string();
        assert!(text.starts_with("tag name cannot be empty. "));
        assert!(text.ends_with("a.dng (locked), b.dng (locked)"), "{text}");
    }
}
