//! # rpe-ai
//!
//! AI mask inference for RawPhotoEditor (#176): ONNX subject segmentation via
//! [`ort`] (ONNX Runtime). Fully decoupled from the engine — this crate turns
//! an RGB image into a `[0,1]` coverage map; `rpe-core` bakes that map into a
//! [`MaskGeometry::Raster`] component like any other mask geometry, so the
//! render pipeline never depends on a model being present.
//!
//! Design (see issue #176):
//! - **Backend**: `ort` cross-platform. On macOS the CoreML execution
//!   provider is registered first; ONNX Runtime falls back to CPU for
//!   unsupported nodes or platforms, so the same code path serves the future
//!   Windows target (#15).
//! - **Model**: `isnet-general-use` (DIS, Apache-2.0), chosen over u2netp in
//!   the issue-176 spike for sharper edges and tighter background rejection.
//! - **Weights**: downloaded on first use ([`fetch::fetch_model`]) from a
//!   pinned URL, verified against a pinned SHA-256, atomically renamed into
//!   place — the render/test path never touches the network.
//!
//! The GUI codes against [`SubjectBackend`] so tests inject a deterministic
//! stub instead of the 176 MB real model.
//!
//! [`MaskGeometry::Raster`]: https://docs.rs/rpe-core

pub mod fetch;
mod subject;

pub use subject::SubjectModel;

use std::path::PathBuf;

/// Inference/model errors. Download errors live in [`fetch::FetchError`].
#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error("failed to load model {path}: {message}")]
    ModelLoad { path: PathBuf, message: String },
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("invalid input image: {0}")]
    BadInput(String),
}

/// A `[0,1]` coverage map at the model's working resolution, row-major.
/// Square for the current models; the consumer resamples into the photo's
/// aspect (the raster geometry stretches the grid over the full final frame).
#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

/// The interface the GUI drives: RGB in, coverage out. Implemented by the
/// real [`SubjectModel`] and by deterministic test stubs.
pub trait SubjectBackend: Send {
    /// Segment the subject of an 8-bit interleaved RGB image (`w*h*3` bytes).
    fn segment(&mut self, rgb: &[u8], w: usize, h: usize) -> Result<Coverage, AiError>;
}

/// A downloadable, pinned model. `sha256` pins the exact artifact; `bytes` is
/// for progress display only (the digest is the integrity check).
#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    /// File name under the models directory.
    pub name: &'static str,
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the model file.
    pub sha256: &'static str,
    /// Expected size, for progress totals.
    pub bytes: u64,
    /// Model input resolution (square).
    pub side: usize,
}

/// Select Subject: ISNet general-use (DIS — "Highly Accurate Dichotomous
/// Image Segmentation", Qin et al., Apache-2.0), the ONNX export re-hosted by
/// the rembg project's model release. Verified in the issue-176 spike:
/// sharper subject edges than u2netp on the repo's real fixture, ~0.6 s CPU
/// inference at 1024².
pub const SUBJECT_MODEL: ModelSpec = ModelSpec {
    name: "isnet-general-use.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-general-use.onnx",
    sha256: "60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a",
    bytes: 178_648_008,
    side: 1024,
};
