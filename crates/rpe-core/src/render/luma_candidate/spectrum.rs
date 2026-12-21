//! Select the expected noise spectrum for the active reconstruction.
use crate::render::{demosaic::Head, DecodedRaw, ProcessVersion, WorkingImage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::render) enum Spectrum {
    White,
    Bayer,
    SixPixelBox,
    EdgeXTrans,
}

impl Spectrum {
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
            Self::Bayer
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
