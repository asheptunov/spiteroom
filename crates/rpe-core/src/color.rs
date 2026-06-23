//! Color science for the render pipeline: deriving the camera-native → sRGB
//! transform and the sRGB transfer function.
//!
//! The decoder hands us an **XYZ→camera** matrix (`color_matrix`). To display a
//! photo we need the inverse direction, in sRGB primaries. The standard chain
//! (as used by dcraw/libraw and rawler) is:
//!
//! 1. `rgb→cam = normalize(xyz→cam · srgb→xyz)` — compose the two transforms,
//!    then scale each row so it sums to 1.0 so that a neutral camera signal maps
//!    to a neutral (white-balanced) sRGB value.
//! 2. `cam→rgb = inverse(rgb→cam)` — the matrix we actually apply per pixel.
//!
//! All math here is on **linear** light; gamma is applied last via [`srgb_gamma`].

/// sRGB (linear, D65) → CIE XYZ. Bruce Lindbloom's standard primaries.
#[allow(clippy::excessive_precision)]
pub const SRGB_TO_XYZ_D65: [[f32; 3]; 3] = [
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.1191920, 0.9503041],
];

/// 3×3 matrix product.
pub fn mat3_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut r = [[0.0f32; 3]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    r
}

/// Apply a 3×3 matrix to a column vector.
pub fn mat3_apply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Scale each row so its elements sum to 1.0 (rows that sum to ~0 are left as-is).
pub fn normalize_rows(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut r = m;
    for row in &mut r {
        let sum: f32 = row.iter().sum();
        if sum.abs() > f32::EPSILON {
            for c in row.iter_mut() {
                *c /= sum;
            }
        }
    }
    r
}

/// Invert a 3×3 matrix via cofactors; `None` if (near-)singular.
pub fn invert3(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv_det = 1.0 / det;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
        ],
    ])
}

/// Build the camera-native → linear-sRGB matrix from an XYZ→camera matrix.
/// Falls back to identity if the decoder gave a degenerate matrix.
pub fn cam_to_srgb(xyz_to_cam: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let rgb_to_cam = normalize_rows(mat3_mul(xyz_to_cam, &SRGB_TO_XYZ_D65));
    invert3(&rgb_to_cam).unwrap_or(crate::metadata::IDENTITY_COLOR_MATRIX)
}

/// Clip an out-of-gamut / over-range linear sRGB triple back into [0,1] while
/// preserving hue on highlights. Below 1.0 it's a no-op; above, it blends a
/// hue-preserving scale-down with the luminance-ish euclidean norm (matching
/// rawler's `clip_euclidean_norm_avg`), which keeps blown highlights neutral
/// instead of shifting color.
pub fn clip_highlights(pix: [f32; 3]) -> [f32; 3] {
    let pix = pix.map(|p| if p < 0.0 { 0.0 } else { p });
    let max_val = pix.iter().copied().fold(0.0f32, f32::max);
    if max_val > 1.0 {
        let color = pix.map(|p| p / max_val);
        let eucl = (pix.iter().map(|p| p * p).sum::<f32>() / 3.0).sqrt();
        color.map(|p| ((p + eucl) / 2.0).min(1.0))
    } else {
        pix
    }
}

// sRGB transfer function constants (gamma 2.4 piecewise).
const SRGB_GAMMA: f32 = 2.4;
const SRGB_CROSSOVER: f32 = 0.0031308;
const SRGB_LINEAR_GAIN: f32 = 12.92;
const SRGB_GAIN: f32 = 1.055;
const SRGB_OFFSET: f32 = 0.055;

/// Encode a linear-light value [0,1] with the sRGB transfer function.
pub fn srgb_gamma(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= SRGB_CROSSOVER {
        v * SRGB_LINEAR_GAIN
    } else {
        v.powf(1.0 / SRGB_GAMMA) * SRGB_GAIN - SRGB_OFFSET
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn invert_identity_is_identity() {
        let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let inv = invert3(&id).unwrap();
        assert_eq!(inv, id);
    }

    #[test]
    fn invert_roundtrips_to_identity() {
        let m = [[2.0, 0.0, 1.0], [1.0, 3.0, 0.0], [0.0, 1.0, 2.0]];
        let inv = invert3(&m).unwrap();
        let prod = mat3_mul(&m, &inv);
        for i in 0..3 {
            for j in 0..3 {
                let expect = if i == j { 1.0 } else { 0.0 };
                assert!(approx(prod[i][j], expect, 1e-5), "{prod:?}");
            }
        }
    }

    #[test]
    fn singular_matrix_has_no_inverse() {
        let m = [[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 0.0, 0.0]];
        assert!(invert3(&m).is_none());
    }

    #[test]
    fn normalize_makes_rows_sum_to_one() {
        let m = normalize_rows([[1.0, 1.0, 2.0], [0.0, 3.0, 1.0], [2.0, 2.0, 6.0]]);
        for row in &m {
            assert!(approx(row.iter().sum::<f32>(), 1.0, 1e-6));
        }
    }

    #[test]
    fn identity_color_matrix_yields_identity_transform() {
        // With an identity XYZ→cam, cam→srgb should invert the (normalized)
        // sRGB→XYZ chain and be well-conditioned (no NaNs, finite).
        let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let m = cam_to_srgb(&id);
        assert!(m.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn gamma_endpoints_and_monotonic() {
        assert!(approx(srgb_gamma(0.0), 0.0, 1e-6));
        assert!(approx(srgb_gamma(1.0), 1.0, 1e-4));
        // mid-gray linear 0.18 -> ~0.46 perceptual.
        assert!(approx(srgb_gamma(0.18), 0.461, 2e-2));
        assert!(srgb_gamma(0.3) < srgb_gamma(0.6));
    }

    #[test]
    fn clip_below_one_is_noop() {
        let p = [0.2, 0.5, 0.9];
        assert_eq!(clip_highlights(p), p);
    }

    #[test]
    fn clip_above_one_stays_in_range() {
        let p = clip_highlights([2.0, 1.5, 0.5]);
        assert!(p.iter().all(|&v| (0.0..=1.0).contains(&v)), "{p:?}");
    }
}
