//! V2.0 rendering, exactly as released in Spiteroom 0.6.0.
//!
//! Frozen. Edits saved in 0.6.0 render through this module, `denoise/v2_0.rs`
//! and `demosaic/v2_0.rs`, so never change what they compute, and copy a shared
//! helper here before changing it. `docs/V2_VERSIONS.md` explains how to add a
//! version, and `tests/v2_reference.rs` compares with renders of 0.6.0.
mod dct;
pub(super) mod manual;
pub(super) mod sharpen;
mod vst;
pub(super) use dct::blend_weight;

use super::{roi, DecodedRaw, Frame};
use crate::denoise::v2_0::NoiseModel;

/// Measured on the whole photo, so crops and previews agree.
pub(super) fn noise_model(raw: &DecodedRaw, frame: &Frame) -> NoiseModel {
    NoiseModel::estimate_mosaic(
        roi(raw),
        raw.metadata.iso,
        frame.bayer,
        |x, y| frame.plane_at(x, y),
        |x, y| frame.signed_at(x, y),
    )
}
