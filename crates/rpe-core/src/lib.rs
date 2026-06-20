//! # rpe-core
//!
//! The engine core for RawPhotoEditor — fully decoupled from any view. It owns:
//!   * RAW decoding ([`raw`]) and a view-agnostic [`metadata`] model,
//!   * the non-destructive [`develop`] edit model, and
//!   * the [`render`] pipeline seam (currently a shell).
//!
//! Persistence, cataloguing, and culling live in the `rpe-catalog` crate, which
//! depends on this one.

pub mod develop;
pub mod error;
pub mod metadata;
pub mod preview;
pub mod raw;
pub mod render;

pub use develop::{Crop, DevelopSettings, WhiteBalance};
pub use error::{CoreError, Result};
pub use metadata::{GpsCoord, ImageMetadata, Orientation};
pub use preview::{embedded_preview, PreviewImage};
pub use raw::{decode, is_supported, probe, DecodedRaw};
pub use render::{Histogram, RenderOutput, RenderStage, Renderer, StubRenderer};
