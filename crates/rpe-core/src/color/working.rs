//! The scene-linear space between camera conversion and display rendering.

use super::{clip_highlights, invert3, mat3_mul, normalize_rows, srgb_gamma, SRGB_TO_XYZ_D65};

/// Chosen by the rendering process. V1 uses linear sRGB with a D65 white.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkingSpace {
    #[default]
    LinearSrgb,
}

impl WorkingSpace {
    /// The columns are the three scaled primary tristimulus values in XYZ.
    /// Their sum gives the reference white at unit RGB.
    pub const fn to_xyz_matrix(self) -> [[f32; 3]; 3] {
        match self {
            Self::LinearSrgb => SRGB_TO_XYZ_D65,
        }
    }

    /// Camera RGB after white balance → linear working RGB. Preserve the V1
    /// order of normalization and inversion and its singular-matrix fallback.
    pub fn camera_matrix(self, xyz_to_cam: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
        let rgb_to_cam = normalize_rows(mat3_mul(xyz_to_cam, &self.to_xyz_matrix()));
        invert3(&rgb_to_cam).unwrap_or(crate::metadata::IDENTITY_COLOR_MATRIX)
    }

    /// Leave the working space for the display-referred tone and chroma
    /// stages. Linear sRGB already has the output primaries, so there is no
    /// extra matrix multiply or rounding step here.
    #[inline]
    pub fn encode_srgb(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::LinearSrgb => clip_highlights(rgb).map(srgb_gamma),
        }
    }
}
