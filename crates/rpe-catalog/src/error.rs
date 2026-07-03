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

    #[error(
        "catalog schema version {0} is newer than this build supports (v{1});          upgrade rpe to open this catalog"
    )]
    SchemaTooNew(i32, i32),
}

pub type Result<T> = std::result::Result<T, CatalogError>;
