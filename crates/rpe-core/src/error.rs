use std::path::PathBuf;

/// Errors surfaced by the engine core.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("output color conversion failed: {0}")]
    OutputColor(String),

    #[error("camera profile: {0}")]
    Profile(String),

    #[error("file not found: {0}")]
    NotFound(PathBuf),

    #[error("unsupported file format for {path}: {reason}")]
    Unsupported { path: PathBuf, reason: String },

    /// The file opens, but its pixels are not the one-value-per-pixel mosaic
    /// that the pipeline develops. See [`crate::ImageMetadata::is_editable`].
    #[error(
        "This RAW type can\u{2019}t be edited or exported yet. Small RAW (sRAW, mRAW) \
         and linear DNG files are preview only."
    )]
    PreviewOnly,

    #[error("failed to decode raw: {0}")]
    Decode(String),

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("image encode error: {0}")]
    Encode(#[from] image::ImageError),
}

pub type Result<T> = std::result::Result<T, CoreError>;
