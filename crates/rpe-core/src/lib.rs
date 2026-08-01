//! # rpe-core
//!
//! The engine core for RawPhotoEditor — fully decoupled from any view. It owns:
//!   * RAW decoding ([`raw`]) and a view-agnostic [`metadata`] model,
//!   * the non-destructive [`develop`] edit model, and
//!   * the [`render`] pipeline seam (currently a shell).
//!
//! Persistence, cataloguing, and culling live in the `rpe-catalog` crate, which
//! depends on this one.

pub mod calibration;
pub mod color;
mod denoise;
pub mod develop;
pub mod error;
pub mod export;
pub mod geometry;
mod mask;
pub mod metadata;
pub mod micro;
pub mod parity;
pub mod preset;
pub mod preview;
pub mod raw;
pub mod render;
#[doc(hidden)]
pub mod test_support;
pub mod xmp;

pub use calibration::Calibration;
pub use develop::{
    BrushStroke, ColorGrade, CombineOp, Crop, DevelopSettings, GradeWheel, LocalAdjustments, Mask,
    MaskComponent, MaskGeometry, Profile, RangeChannel, RangeMask, RasterSource, Sharpen,
    StrokePoint, WhiteBalance,
};
pub use error::{CoreError, Result};
pub use export::{ExportFormat, DEFAULT_JPEG_QUALITY};
pub use mask::coverage_in_frame;
pub use metadata::{CfaColor, GpsCoord, ImageMetadata, Orientation};
pub use micro::MicroReport;
pub use parity::{compare as parity_compare, ParityOptions, ParityReport};
pub use preset::{
    DevelopPreset, DevelopPresetPayload, DevelopPresetScope, PresetOrigin, PresetProvenance,
    DEVELOP_PRESET_SCHEMA_VERSION,
};
pub use preview::{embedded_preview, render_preview, PreviewImage};
pub use raw::{
    decode, decode_frame, extract_frame_to_dng, frame_count, is_supported, probe, probe_frame,
    DecodedRaw, DNG_SOFTWARE,
};
pub use render::{
    ClipModes, ClipSummary, CpuRenderer, Histogram, RenderOutput, RenderParams, RenderStage,
    RenderedImage, RenderedMaskCoverage, Renderer, RgbHistogram, WorkingImage, CLIP_OVERLAY_ALPHA,
    HIGH_CLIP_COLORS, LOW_CLIP_COLORS,
};
