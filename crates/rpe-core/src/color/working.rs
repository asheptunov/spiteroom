//! The scene-linear space between camera conversion and display rendering.

use super::{
    clip_highlights, invert3, mat3_apply, mat3_mul, normalize_rows, srgb_gamma, SRGB_TO_XYZ_D65,
};

// Linear ProPhoto (RIMM) primaries, D50 xy = (0.3457, 0.3585). The working
// values never use the nonlinear ROMM transfer curve.
const PROPHOTO_TO_XYZ_D50: [[f32; 3]; 3] = [
    [0.7977666, 0.1351813, 0.031347733],
    [0.28807482, 0.7118352, 0.00008993694],
    [0.0, 0.0, 0.8251046],
];

// Precompose once for the pixel loop. Computed in f64 as inverse(S) * A * P,
// with S and P the native RGB → XYZ matrices, and A the linear Bradford
// adaptation from P's D50 to the existing D65 [0.95047, 1, 1.08883].
const PROPHOTO_TO_SRGB: [[f32; 3]; 3] = [
    [2.0341547, -0.7274548, -0.3066996],
    [-0.22883475, 1.2317454, -0.002910788],
    [-0.008565975, -0.1532899, 1.1618559],
];

/// Chosen by the rendering process. V1 uses linear sRGB with a D65 white.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WorkingSpace {
    #[default]
    #[serde(rename = "linear_srgb")]
    LinearSrgb,
    /// Linear ProPhoto RGB, D50. An explicit choice for V2 Linear edits.
    #[serde(rename = "linear_prophoto")]
    LinearProPhoto,
}

impl WorkingSpace {
    pub(crate) fn is_srgb(&self) -> bool {
        *self == Self::LinearSrgb
    }

    /// Linear working primaries → D65 linear sRGB, including chromatic adaptation.
    /// Use this to change the basis of a look matrix fitted in sRGB.
    pub const fn to_linear_srgb_matrix(self) -> [[f32; 3]; 3] {
        match self {
            Self::LinearSrgb => crate::metadata::IDENTITY_COLOR_MATRIX,
            Self::LinearProPhoto => PROPHOTO_TO_SRGB,
        }
    }

    /// The columns are the three scaled primary tristimulus values in XYZ.
    /// Their sum gives this space's native reference white at unit RGB.
    pub const fn to_xyz_matrix(self) -> [[f32; 3]; 3] {
        match self {
            Self::LinearSrgb => SRGB_TO_XYZ_D65,
            Self::LinearProPhoto => PROPHOTO_TO_XYZ_D50,
        }
    }

    /// White-balanced camera RGB → working RGB for a decoder XYZ D65 →
    /// camera matrix. Adapt the working primaries to D65 before normalization.
    /// V1 keeps its original order of operations and singular-matrix fallback.
    pub fn camera_matrix(self, xyz_to_cam: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
        let to_d65 = match self {
            Self::LinearSrgb => SRGB_TO_XYZ_D65,
            Self::LinearProPhoto => mat3_mul(&SRGB_TO_XYZ_D65, &PROPHOTO_TO_SRGB),
        };
        let rgb_to_cam = normalize_rows(mat3_mul(xyz_to_cam, &to_d65));
        invert3(&rgb_to_cam).unwrap_or(crate::metadata::IDENTITY_COLOR_MATRIX)
    }

    /// White-balanced reference camera RGB → working RGB using the selected
    /// DCP ForwardMatrix, which already targets XYZ D50. The caller handles
    /// illuminant interpolation, analog balance and camera calibration.
    pub fn forward_matrix(self, camera_to_xyz_d50: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
        let from_d50 = invert3(&PROPHOTO_TO_XYZ_D50).expect("fixed ProPhoto primaries");
        let prophoto = mat3_mul(&from_d50, camera_to_xyz_d50);
        match self {
            Self::LinearProPhoto => prophoto,
            Self::LinearSrgb => mat3_mul(&PROPHOTO_TO_SRGB, &prophoto),
        }
    }

    /// Convert primaries and adapt the white point, preserving negative
    /// channels and highlight headroom. No gamut mapping or transfer curve.
    #[inline]
    pub fn to_linear_srgb(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::LinearSrgb => rgb,
            Self::LinearProPhoto => mat3_apply(&PROPHOTO_TO_SRGB, rgb),
        }
    }

    /// Leave the working space for the display-referred tone and chroma
    /// stages. Linear sRGB already has the output primaries, so there is no
    /// extra matrix multiply or rounding step here.
    #[inline]
    pub fn encode_srgb(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::LinearSrgb => clip_highlights(rgb).map(srgb_gamma),
            Self::LinearProPhoto => map_to_gamut(self.to_linear_srgb(rgb), false).map(srgb_gamma),
        }
    }
}

/// The current DCP Camera tone has already rolled off individual channels.
/// Ease the remaining highlights into sRGB to avoid sharp color steps.
#[inline]
pub(crate) fn encode_camera_tone(prophoto: [f32; 3]) -> [f32; 3] {
    map_to_gamut(WorkingSpace::LinearProPhoto.to_linear_srgb(prophoto), true).map(srgb_gamma)
}

/// Intersect the ray from the equal-luminance gray to the color with the
/// sRGB cube. Scaling every channel difference equally preserves linear RGB
/// hue, including for colors with both negative and over-range channels.
#[inline]
fn map_to_gamut([r, g, b]: [f32; 3], soften: bool) -> [f32; 3] {
    let low = r.min(g).min(b);
    let high = r.max(g).max(b);
    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return [0.0; 3];
    }
    let safe_peak = if soften { 0.75 } else { 1.0 };
    if low >= 0.0 && high <= safe_peak {
        return [r, g, b];
    }
    let [yr, yg, yb] = SRGB_TO_XYZ_D65[1];
    let y = yr * r + yg * g + yb * b;
    if y <= 0.0 || y >= 1.0 {
        return [y.clamp(0.0, 1.0); 3];
    }
    let mut scale = 1.0_f32;
    if low < 0.0 {
        scale = y / (y - low);
    }
    // q measures how much of the remaining headroom this chroma uses.
    // Bend q towards 1 with a quadratic that joins both straight segments
    // tangentially. The common scale preserves luminance and channel order.
    if soften {
        let q = (high - y) * scale / (1. - y);
        if q > 0.75 && q < 1.25 {
            scale *= 1. - (q - 0.75).powi(2) / q;
        } else if q <= 0.75 && low >= 0. {
            return [r, g, b];
        }
    }
    if high > 1.0 {
        scale = scale.min((1.0 - y) / (high - y));
    }
    [r, g, b].map(|v| (y + scale * (v - y)).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_tone_eases_into_gamut_at_constant_luminance() {
        let [yr, yg, yb] = SRGB_TO_XYZ_D65[1];
        let y = 0.85;
        let mut last = 0.;
        for i in 0..=1600 {
            // Move along a constant-Y yellow ray through and beyond red clipping.
            let q = i as f32 * 0.001;
            let r = y + q * (1. - y);
            let b = y - 0.50 * q;
            let g = (y - yr * r - yb * b) / yg;
            let input = [r, g, b];
            let out = map_to_gamut(input, true);
            assert!((out[0] * yr + out[1] * yg + out[2] * yb - y).abs() < 1e-6);
            assert!(out[0] >= out[1] - 1e-6 && out[1] >= out[2] - 1e-6);
            assert!(out[0] >= last - 1e-6 && out[0] <= 1.);
            if !(0.75..=1.25).contains(&q) {
                assert_eq!(out, map_to_gamut(input, false));
            }
            if i == 1000 {
                // At the old boundary the blue component now lifts gently.
                assert!((out[2] - 0.38125).abs() < 1e-5);
            }
            last = out[0];
        }
    }
}
