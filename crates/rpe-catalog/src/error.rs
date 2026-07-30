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

    #[error(
        "asset {0} has no active Develop version mapping (catalog integrity fault; \
         run a deep integrity check)"
    )]
    NoActiveDevelopVersion(i64),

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

    #[error("Develop batch cancelled after {completed} of {total} photos")]
    DevelopBatchCancelled { completed: usize, total: usize },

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

    #[error("catalog has no on-disk path; in-memory catalogs cannot be backed up")]
    NoBackupPath,

    #[error("catalog integrity check failed: {0:?}")]
    IntegrityFailed(IntegrityReport),

    #[error("tag name cannot be empty")]
    EmptyTagName,

    #[error("tag not found: {0}")]
    TagNotFound(String),
}

pub type Result<T> = std::result::Result<T, CatalogError>;
