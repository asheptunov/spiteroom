//! # rpe-core
//!
//! The engine core for Spiteroom — fully decoupled from any view. It owns:
//!   * RAW decoding ([`raw`]) and a view-agnostic [`metadata`] model,
//!   * the non-destructive [`develop`] edit model, and
//!   * the [`render`] pipeline seam (currently a shell).
//!
//! Persistence, cataloguing, and culling live in the `rpe-catalog` crate, which
//! depends on this one.

pub mod brand {
    //! Application brand constants compiled from `brand.toml`.
    include!(concat!(env!("OUT_DIR"), "/brand.rs"));
}
pub mod calibration;
pub mod color;
pub mod crop;
pub mod dcp;
mod denoise;
pub mod denoise_codec;
pub mod denoise_color;
pub mod develop;
pub mod dng_opcodes;
pub mod error;
pub mod export;
pub mod geometry;
mod mask;
pub mod metadata;
pub mod metadata_display;
pub mod micro;
pub mod orientation_edit;
pub mod parity;
pub mod preview;
pub mod raw;
pub mod render;
#[doc(hidden)]
pub mod test_support;
pub mod xmp;

pub use calibration::Calibration;
pub use develop::{
    AdaptiveToneVersion, BrushStroke, ColorGrade, CombineOp, Crop, DevelopSettings, GradeWheel,
    LocalAdjustments, Mask, MaskComponent, MaskGeometry, ProcessVersion, Profile, RangeChannel,
    RangeMask, RasterSource, Sharpen, StrokePoint, V2Minor, WhiteBalance,
};
pub use error::{CoreError, Result};
pub use export::{ExportFormat, DEFAULT_JPEG_QUALITY};
pub use mask::{coverage_for_edit, coverage_in_frame};
pub use metadata::{CfaColor, GpsCoord, ImageMetadata, Orientation};
pub use micro::MicroReport;
pub use parity::{compare as parity_compare, ParityOptions, ParityReport};
pub use preview::{
    embedded_preview, embedded_thumbnail, render_preview, render_preview_frame, PreviewImage,
};
pub use raw::{
    decode, decode_frame, extract_frame_to_dng, frame_count, is_supported, probe, probe_frame,
    DecodedRaw, DNG_SOFTWARE,
};
pub use render::{
    clipping_overlay_rgba, AiPlate, ClipModes, ClipSummary, CpuRenderer, Histogram, RenderOutput,
    RenderParams, RenderStage, RenderedImage, RenderedMaskCoverage, Renderer, RgbHistogram,
    WorkingImage, CLIP_OVERLAY_ALPHA, HIGH_CLIP_COLORS, LOW_CLIP_COLORS,
};
