//! # rpe-ai
//!
//! AI mask inference for Spiteroom (#176): ONNX subject segmentation via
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

pub mod denoise;
pub mod denoise_process;
pub mod denoise_session;
pub mod denoise_store;
pub mod denoise_tiles;
pub mod denoise_worker;
pub mod fdncnn;
pub mod fetch;
#[cfg(windows)]
mod rtx_native;
pub mod rtx_store;
mod semantic;
mod subject;

pub use semantic::SemanticModel;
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

/// The semantic counterpart of [`SubjectBackend`]: coverage for a *set* of
/// ADE20K classes rather than a single salient object.
///
/// A separate trait, not a widened [`SubjectBackend`], because the two models
/// have genuinely different output contracts — one map versus 150 class planes.
/// Widening would force every existing caller and stub to carry a `classes`
/// argument it ignores.
pub trait SemanticBackend: Send {
    /// Coverage for the union of `classes` over an 8-bit interleaved RGB image.
    fn segment_classes(
        &mut self,
        rgb: &[u8],
        w: usize,
        h: usize,
        classes: &[u16],
    ) -> Result<Coverage, AiError>;
}

/// Number of classes the ADE20K scene-parsing models predict.
pub const ADE20K_CLASSES: usize = 150;

/// A named group of ADE20K classes the user can mask in one click.
///
/// Indices are 0-based into the model's class dimension, verified against the
/// canonical `object150_info.csv` (which is 1-based — hence the offset) shipped
/// with the reference implementation. Grouped by what a photographer would call
/// the thing, not by ADE20K's taxonomy: "Vegetation" is tree+grass+plant, not
/// three separate menu entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticTarget {
    Sky,
    Vegetation,
    Water,
    Building,
    Person,
    Ground,
}

impl SemanticTarget {
    /// Every target, in the order the mask menu lists them.
    pub const ALL: [SemanticTarget; 6] = [
        SemanticTarget::Sky,
        SemanticTarget::Vegetation,
        SemanticTarget::Water,
        SemanticTarget::Building,
        SemanticTarget::Person,
        SemanticTarget::Ground,
    ];

    /// The ADE20K class indices this target covers.
    pub const fn classes(self) -> &'static [u16] {
        match self {
            // 2 sky
            SemanticTarget::Sky => &[2],
            // 4 tree, 9 grass, 17 plant
            SemanticTarget::Vegetation => &[4, 9, 17],
            // 21 water, 26 sea, 60 river, 128 lake
            SemanticTarget::Water => &[21, 26, 60, 128],
            // 1 building, 25 house
            SemanticTarget::Building => &[1, 25],
            // 12 person
            SemanticTarget::Person => &[12],
            // 13 earth, 6 road, 11 sidewalk, 46 sand, 94 land
            SemanticTarget::Ground => &[13, 6, 11, 46, 94],
        }
    }

    /// Menu label.
    pub const fn label(self) -> &'static str {
        match self {
            SemanticTarget::Sky => "Sky",
            SemanticTarget::Vegetation => "Vegetation",
            SemanticTarget::Water => "Water",
            SemanticTarget::Building => "Building",
            SemanticTarget::Person => "Person",
            SemanticTarget::Ground => "Ground",
        }
    }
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
    /// Per-channel mean subtracted after scaling the input to `[0,1]`.
    pub mean: [f32; 3],
    /// Per-channel divisor applied after the mean shift.
    pub std: [f32; 3],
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
    // ISNet's reference recipe is `v/255 - 0.5` with no scaling, which this
    // expresses as mean 0.5 / std 1.0. `preprocess_bit_identical_to_isnet_recipe`
    // pins that these numbers reproduce the pre-generalization formula exactly.
    mean: [0.5, 0.5, 0.5],
    std: [1.0, 1.0, 1.0],
};

/// Select Sky / Vegetation / Water / Building / Person / Ground: MIT CSAIL's
/// ADE20K scene-parsing reference model (`ade20k-resnet50dilated-ppm_deepsup`
/// from [semantic-segmentation-pytorch]), encoder+decoder fused into one ONNX
/// graph by `scripts/export-semantic-onnx.py`.
///
/// The graph emits `[1, 150, side, side]` **probabilities** — the reference
/// decoder's `use_softmax=True` path already interpolates to the output grid
/// and softmaxes — so a target's coverage is just the sum of its class planes.
///
/// `side` is 576 rather than 512 because the PPM decoder adaptive-pools at
/// scales 1/2/3/6 over a `side/8` feature map; 512/8 = 64 is not divisible by
/// 6 and fails to export at all, while 576/8 = 72 is.
///
/// **Licensing — not fully permissive.** The implementation and annotations are
/// BSD-3-Clause (no commercial or weight-redistribution restriction), but the
/// ADE20K *images* are licensed for "non-commercial research and educational
/// purposes" (<https://ade20k.csail.mit.edu/terms/>) and the terms are silent on
/// weights trained from them. The repo owner accepted that restriction for a
/// personal, non-distributed editor; revisit before any commercial release.
///
/// Verified in the issue-236 spike on `samples/fuji_xt1.RAF` and
/// `samples/_MG_2677.CR2`: sky tracks a jagged mountain ridgeline without
/// mistaking sunlit snow for sky, and building confidently separates a mural
/// facade and a glass tower from sky and pavement. ~2.1 s CPU inference.
pub const SEMANTIC_MODEL: ModelSpec = ModelSpec {
    name: "ade20k-resnet50-ppm.onnx",
    // Hosted on a separate public repo, not this one — `raw-photo-editor` is
    // private and `fetch_model` is unauthenticated, so a release asset here
    // would 404 for end users. Mirrors SUBJECT_MODEL's off-repo hosting.
    url: "https://github.com/bryanw121/rpe-ai-models/releases/download/ai-models/ade20k-resnet50-ppm.onnx",
    sha256: "97022dd1fb08c6d823b79c00def4c6f3d8c49a5da3bfbcc90252bbd7b3b010d9",
    bytes: 187_049_454,
    side: 576,
    // ImageNet normalization, as used by the reference implementation's dataset
    // pipeline (`mit_semseg/dataset.py`).
    mean: [0.485, 0.456, 0.406],
    std: [0.229, 0.224, 0.225],
};
