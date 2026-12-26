//! Select the expected noise spectrum for the active reconstruction.
use crate::render::{demosaic::Head, DecodedRaw, ProcessVersion, WorkingImage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::render) enum Spectrum {
    White,
    Bayer,
    EdgeBayer,
    SixPixelBox,
    EdgeXTrans,
}

/// Noise left in each 8x8 cosine term by edge-aware Bayer reconstruction, as a
/// share of the sensor's own noise. The mosaic filter (#715) takes out most of
/// the finest detail, so equal thresholds would underrate coarse grain. Measured
/// on synthetic flat patches at ISO 400 to 12800, with two white balances. The
/// shape hardly changes between them. Measure it again if that filter changes.
const EDGE_BAYER_NOISE: [[f32; 8]; 8] = [
    [1.08, 1.06, 1.07, 1.04, 0.92, 0.72, 0.45, 0.22],
    [1.06, 1.07, 1.04, 1.02, 0.93, 0.72, 0.50, 0.31],
    [1.07, 1.04, 1.01, 1.00, 0.90, 0.74, 0.54, 0.38],
    [1.04, 1.02, 1.00, 0.92, 0.85, 0.72, 0.56, 0.43],
    [0.92, 0.93, 0.90, 0.85, 0.77, 0.65, 0.51, 0.40],
    [0.72, 0.72, 0.74, 0.72, 0.65, 0.54, 0.42, 0.31],
    [0.45, 0.50, 0.54, 0.56, 0.51, 0.42, 0.28, 0.18],
    [0.22, 0.31, 0.38, 0.43, 0.40, 0.31, 0.18, 0.09],
];

impl Spectrum {
    pub(in crate::render) fn is_bayer(self) -> bool {
        matches!(self, Self::Bayer | Self::EdgeBayer)
    }

    /// Factors that bring expected noise in every cosine term to one level.
    pub(super) fn known_scales(self) -> Option<[[f32; 8]; 8]> {
        (self == Self::EdgeBayer).then(|| EDGE_BAYER_NOISE.map(|row| row.map(f32::recip)))
    }

    // Probe heads always use edge reconstruction, even with the switch off.
    pub(in crate::render) fn new(
        head: &WorkingImage,
        raw: &DecodedRaw,
        version: ProcessVersion,
    ) -> Self {
        if head.downsample == 1
            && version == ProcessVersion::V2
            && raw.metadata.cfa_dims() == (2, 2)
            && crate::render::demosaic::supported(&raw.metadata)
        {
            if matches!(head.demosaic, Head::Cached { edge: false, .. }) {
                Self::Bayer
            } else {
                Self::EdgeBayer
            }
        } else if head.downsample != 1 || raw.metadata.cfa_dims() != (6, 6) {
            Self::White
        } else if matches!(head.demosaic, Head::Cached { edge: false, .. }) {
            Self::SixPixelBox
        } else if version == ProcessVersion::V2 {
            Self::EdgeXTrans
        } else {
            Self::White
        }
    }
}
