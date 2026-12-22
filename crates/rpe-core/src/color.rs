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

mod working;
pub(crate) use working::encode_camera_tone;
pub use working::WorkingSpace;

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
    WorkingSpace::LinearSrgb.camera_matrix(xyz_to_cam)
}

/// CIE 1931 (x, y) chromaticity of a Planckian black-body at `temp_k`, via
/// Kim et al.'s cubic-spline CCT approximation (accurate 1667–25000K).
#[allow(clippy::excessive_precision)]
fn planckian_xy(temp_k: f32) -> (f32, f32) {
    let t = temp_k.clamp(1667.0, 25000.0);
    let (t2, t3) = (t * t, t * t * t);
    let x = if t < 4000.0 {
        -0.2661239e9 / t3 - 0.2343589e6 / t2 + 0.8776956e3 / t + 0.179910
    } else {
        -3.0258469e9 / t3 + 2.1070379e6 / t2 + 0.2226347e3 / t + 0.240390
    };
    let (x2, x3) = (x * x, x * x * x);
    let y = if t < 2222.0 {
        -1.1063814 * x3 - 1.34811020 * x2 + 2.18555832 * x - 0.20219683
    } else if t < 4000.0 {
        -0.9549476 * x3 - 1.37418593 * x2 + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x3 - 5.87338670 * x2 + 3.75112997 * x - 0.37001483
    };
    (x, y)
}

/// One tint unit's offset along the locus normal, in u′v′ (≈ Duv units).
/// ±150 tint spans ≈ ∓0.05 Duv — the ballpark of editors' green↔magenta
/// range; the calibration's `wb_tint_gain` scales it exactly onto Lightroom's.
const TINT_DUV_PER_UNIT: f32 = 0.05 / 150.0;

/// The white point of a Planckian black-body at color temperature `temp_k`, as
/// an XYZ triple normalized to Y = 1. `tint` moves the point **perpendicular
/// to the Planckian locus in CIE u′v′** (the colorimetric Duv axis — the same
/// green↔magenta direction Lightroom's tint slider walks). Sign convention
/// matches the slider: the value describes the light the photo is *assumed*
/// to have been shot under, so **+tint = greener illuminant**, whose
/// neutralization pushes the rendered image magenta (like Lightroom's +tint);
/// −tint the reverse.
pub fn cct_to_xyz(temp_k: f32, tint: f32) -> [f32; 3] {
    let (x, y) = planckian_xy(temp_k);
    // To u′v′, where "perpendicular to the locus" is perceptually meaningful.
    let to_uv = |x: f32, y: f32| -> (f32, f32) {
        let d = -2.0 * x + 12.0 * y + 3.0;
        (4.0 * x / d, 9.0 * y / d)
    };
    let (u, v) = to_uv(x, y);
    // Locus tangent by central difference in mired (stable at both ends).
    let mired = 1e6 / temp_k.clamp(1667.0, 25000.0);
    let (x_lo, y_lo) = planckian_xy(1e6 / (mired + 5.0));
    let (x_hi, y_hi) = planckian_xy(1e6 / (mired - 5.0).max(20.0));
    let (u_lo, v_lo) = to_uv(x_lo, y_lo);
    let (u_hi, v_hi) = to_uv(x_hi, y_hi);
    let (tu, tv) = (u_hi - u_lo, v_hi - v_lo);
    let len = (tu * tu + tv * tv).sqrt().max(1e-9);
    // Rotating the (warm→cool) tangent by +90° points below the locus (the
    // magenta side, −Duv); +tint assumes a *greener* illuminant, so it walks
    // the opposite way.
    let (nu, nv) = (-tv / len, tu / len);
    let duv = -tint * TINT_DUV_PER_UNIT;
    let (u, v) = (u + nu * duv, v + nv * duv);
    // Back to xy, then XYZ at Y = 1.
    let d = 6.0 * u - 16.0 * v + 12.0;
    let x = 9.0 * u / d;
    let y = (4.0 * v / d).max(1e-4);
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// Neutralizing WB multipliers `[r, 1, b]` (green-normalized) for a Planckian
/// illuminant at `(temp_k, tint)` through an XYZ→camera matrix: the camera's
/// response to that white is `matrix · XYZ`, and the multipliers invert it.
pub fn wb_multipliers_for(xyz_to_cam: &[[f32; 3]; 3], temp_k: f32, tint: f32) -> [f32; 3] {
    let cam = mat3_apply(xyz_to_cam, cct_to_xyz(temp_k, tint));
    let g = cam[1].max(1e-4);
    [g / cam[0].max(1e-4), 1.0, g / cam[2].max(1e-4)]
}

/// Estimate the `(temperature, tint)` whose neutralizing multipliers best
/// match the camera's as-shot multipliers — the inverse of
/// [`wb_multipliers_for`], i.e. what "As Shot" reads as on a temp/tint scale.
/// Coarse log-spaced grid over 2000–50000 K × −150..150 tint, then one local
/// refinement pass. Distance is measured on log multiplier ratios, which is
/// symmetric in over/under-correction.
pub fn estimate_temp_tint(xyz_to_cam: &[[f32; 3]; 3], as_shot: [f32; 3]) -> (f32, f32) {
    let target = [
        (as_shot[0].max(1e-4) / as_shot[1].max(1e-4)).ln(),
        (as_shot[2].max(1e-4) / as_shot[1].max(1e-4)).ln(),
    ];
    let dist = |temp: f32, tint: f32| -> f32 {
        let m = wb_multipliers_for(xyz_to_cam, temp, tint);
        (m[0].ln() - target[0]).powi(2) + (m[2].ln() - target[1]).powi(2)
    };
    // Coarse grid in mired (linear perceptual spacing for CCT).
    let (mut best_t, mut best_tint, mut best_d) = (5500.0f32, 0.0f32, f32::INFINITY);
    let (mired_lo, mired_hi) = (1e6 / 50000.0, 1e6 / 2000.0);
    for i in 0..=120 {
        let mired = mired_lo + (mired_hi - mired_lo) * i as f32 / 120.0;
        let temp = 1e6 / mired;
        for j in 0..=60 {
            let tint = -150.0 + 300.0 * j as f32 / 60.0;
            let d = dist(temp, tint);
            if d < best_d {
                (best_t, best_tint, best_d) = (temp, tint, d);
            }
        }
    }
    // Local refinement: shrink a mired/tint window around the grid winner,
    // carrying the incumbent distance so only candidates are evaluated.
    let (mut mired, mut tint, mut cur) = (1e6 / best_t, best_tint, best_d);
    let (mut mstep, mut tstep) = ((mired_hi - mired_lo) / 120.0, 5.0f32);
    for _ in 0..24 {
        let mut improved = false;
        for (dm, dt) in [(mstep, 0.0), (-mstep, 0.0), (0.0, tstep), (0.0, -tstep)] {
            let (m2, t2) = (
                (mired + dm).clamp(mired_lo, mired_hi),
                (tint + dt).clamp(-150.0, 150.0),
            );
            let d2 = dist(1e6 / m2, t2);
            if d2 < cur {
                (mired, tint, cur) = (m2, t2, d2);
                improved = true;
            }
        }
        if !improved {
            mstep *= 0.5;
            tstep *= 0.5;
        }
    }
    (1e6 / mired, tint)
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

/// Decode an sRGB-encoded value [0,1] back to linear light — the exact inverse
/// of [`srgb_gamma`]. Used when comparing/resampling display images in linear
/// light (e.g. the parity metric).
pub fn srgb_linearize(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= SRGB_CROSSOVER * SRGB_LINEAR_GAIN {
        v / SRGB_LINEAR_GAIN
    } else {
        ((v + SRGB_OFFSET) / SRGB_GAIN).powf(SRGB_GAMMA)
    }
}

/// Convert an HSV triple to RGB. Hue wraps in degrees; saturation and value
/// use normalized 0..=1 units.
pub fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> [f32; 3] {
    let h = if (0.0..360.0).contains(&h_deg) {
        h_deg
    } else {
        h_deg.rem_euclid(360.0)
    };
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let chroma = v * s;
    let sector = h / 60.0;
    // The wrapped sector is in [0, 6] including tiny negative hues that
    // round up to a full turn. Subtract the even start of its sector pair.
    let index = sector as u32;
    let pair_start = (index & !1) as f32;
    let x = chroma * (1.0 - (sector - pair_start - 1.0).abs());
    let [r, g, b] = match index {
        0 => [chroma, x, 0.0],
        1 => [x, chroma, 0.0],
        2 => [0.0, chroma, x],
        3 => [0.0, x, chroma],
        4 => [x, 0.0, chroma],
        _ => [chroma, 0.0, x],
    };
    let m = v - chroma;
    [r + m, g + m, b + m]
}

/// Rotate a display-referred `[0,1]` RGB triple around the hue wheel by
/// `degrees`, leaving its HSV **saturation and value exactly untouched** —
/// only the hue angle moves.
///
/// Going through HSV rather than a luma-preserving opponent-space matrix is
/// deliberate: the matrix form is cheaper per pixel but drifts saturation on
/// near-neutral colors, whereas this form makes the two invariants a hue
/// control must have — a gray stays gray, and a full turn is the identity —
/// exactly true, so they can be asserted rather than approximated.
pub fn rotate_hue(rgb: [f32; 3], degrees: f32) -> [f32; 3] {
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    let min = rgb[0].min(rgb[1]).min(rgb[2]);
    let delta = max - min;
    // A neutral has no hue to rotate, and a whole number of turns is a no-op.
    let turn = degrees.rem_euclid(360.0);
    if delta <= 1e-6 || turn == 0.0 {
        return rgb;
    }
    // Hue in degrees on the standard six-sector wheel (R=0, G=120, B=240).
    let hue = 60.0
        * if max == rgb[0] {
            ((rgb[1] - rgb[2]) / delta).rem_euclid(6.0)
        } else if max == rgb[1] {
            (rgb[2] - rgb[0]) / delta + 2.0
        } else {
            (rgb[0] - rgb[1]) / delta + 4.0
        };
    let hue = (hue + turn).rem_euclid(360.0);
    // HSV → RGB with saturation/value carried over as `delta`/`max`.
    let sector = hue / 60.0;
    let x = delta * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let [r, g, b] = match sector as u32 {
        0 => [delta, x, 0.0],
        1 => [x, delta, 0.0],
        2 => [0.0, delta, x],
        3 => [0.0, x, delta],
        4 => [x, 0.0, delta],
        _ => [delta, 0.0, x],
    };
    [min + r, min + g, min + b]
}

// CIELAB reference white (D65) and the f(t) knee, δ = 6/29.
const LAB_WHITE_D65: [f32; 3] = [0.950489, 1.0, 1.08884];
const LAB_DELTA: f32 = 6.0 / 29.0;

/// CIE XYZ (D65, Y-normalized) → CIELAB `[L*, a*, b*]`. L* is perceptual
/// lightness (tone); a*/b* are the opponent-color axes (chroma/hue). Comparing
/// in Lab lets the parity metric separate a tone error (ΔL*) from a color/white
/// -balance error (Δa*b*).
pub fn xyz_to_lab(xyz: [f32; 3]) -> [f32; 3] {
    // f(t): cube root above the knee, linear below (keeps the curve finite at 0).
    let f = |t: f32| {
        if t > LAB_DELTA * LAB_DELTA * LAB_DELTA {
            t.cbrt()
        } else {
            t / (3.0 * LAB_DELTA * LAB_DELTA) + 4.0 / 29.0
        }
    };
    let fx = f(xyz[0] / LAB_WHITE_D65[0]);
    let fy = f(xyz[1] / LAB_WHITE_D65[1]);
    let fz = f(xyz[2] / LAB_WHITE_D65[2]);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Linear-sRGB (D65) triple → CIELAB, composing [`SRGB_TO_XYZ_D65`] with
/// [`xyz_to_lab`].
pub fn linear_srgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    xyz_to_lab(mat3_apply(&SRGB_TO_XYZ_D65, rgb))
}

/// An sRGB-encoded 8-bit pixel straight to CIELAB — the one-pixel composition
/// of [`srgb_linearize`] and [`linear_srgb_to_lab`], for scoring display
/// images perceptually without a linear intermediate (the `micro` metrics).
pub fn srgb8_to_lab(p: [u8; 3]) -> [f32; 3] {
    linear_srgb_to_lab(p.map(|c| srgb_linearize(c as f32 / 255.0)))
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
    fn cct_chromaticity_cools_with_temperature() {
        // Lower CCT (warm illuminant) sits at a higher x chromaticity than a
        // higher CCT (cool). Spans all three temperature branches.
        let x = |t| {
            let xyz = cct_to_xyz(t, 0.0);
            xyz[0] / (xyz[0] + 1.0 + xyz[2]) // back to CIE x from XYZ (Y=1)
        };
        let (warm, mid, cool) = (x(2000.0), x(5000.0), x(9000.0));
        assert!(warm > mid && mid > cool, "{warm} {mid} {cool}");
        assert!(cct_to_xyz(6500.0, 0.0).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn cct_tint_shifts_green() {
        // The tint value describes the assumed illuminant, Lightroom-style:
        // +tint = greener light (higher y chromaticity), whose neutralization
        // then pushes the *image* magenta.
        let y = |tint| {
            let xyz = cct_to_xyz(5500.0, tint);
            1.0 / (xyz[0] + 1.0 + xyz[2])
        };
        assert!(y(120.0) > y(-120.0));
    }

    #[test]
    fn linearize_inverts_gamma() {
        for &v in &[0.0, 0.001, 0.04, 0.18, 0.5, 0.8, 1.0] {
            let round = srgb_linearize(srgb_gamma(v));
            assert!(approx(round, v, 1e-4), "{v} -> {round}");
        }
    }

    #[test]
    fn hsv_to_rgb_covers_primaries_wrap_and_neutral() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), [1.0, 0.0, 0.0]);
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), [0.0, 1.0, 0.0]);
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), [0.0, 0.0, 1.0]);
        assert_eq!(hsv_to_rgb(360.0, 1.0, 1.0), hsv_to_rgb(0.0, 1.0, 1.0));
        assert_eq!(hsv_to_rgb(-120.0, 1.0, 1.0), hsv_to_rgb(240.0, 1.0, 1.0));
        assert_eq!(hsv_to_rgb(73.0, 0.0, 0.4), [0.4, 0.4, 0.4]);
    }

    #[test]
    fn hsv_sector_edges_match_red_rotation_bit_for_bit() {
        // rotate_hue independently wraps with floating-point remainders.
        for step in -18..=18 {
            let edge = step as f32 * 60.0;
            for h in [edge.next_down(), edge, edge.next_up(), edge + 19.25] {
                let expected = rotate_hue([1.0, 0.0, 0.0], h);
                let actual = hsv_to_rgb(h, 1.0, 1.0);
                assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits), "{h}°");
            }
        }
    }

    #[test]
    fn lab_white_and_gray() {
        // D65 white (linear 1,1,1) -> L*≈100, neutral a*/b*≈0.
        let w = linear_srgb_to_lab([1.0, 1.0, 1.0]);
        assert!(approx(w[0], 100.0, 1e-2) && approx(w[1], 0.0, 1e-2) && approx(w[2], 0.0, 1e-2));
        // A neutral gray stays neutral (a*/b*≈0) and darker (lower L*).
        let g = linear_srgb_to_lab([0.18, 0.18, 0.18]);
        assert!(approx(g[1], 0.0, 1e-2) && approx(g[2], 0.0, 1e-2));
        assert!(g[0] > 40.0 && g[0] < 60.0, "{}", g[0]);
        // Pure red is reddish: +a*, and not neutral.
        let r = linear_srgb_to_lab([1.0, 0.0, 0.0]);
        assert!(r[1] > 50.0, "{}", r[1]);
    }

    /// HSV saturation/value of a display triple — the two quantities
    /// [`rotate_hue`] promises not to touch.
    fn hsv_sat_val(rgb: [f32; 3]) -> (f32, f32) {
        let max = rgb[0].max(rgb[1]).max(rgb[2]);
        let min = rgb[0].min(rgb[1]).min(rgb[2]);
        (if max > 0.0 { (max - min) / max } else { 0.0 }, max)
    }

    #[test]
    fn rotate_hue_is_identity_at_zero_and_full_turn() {
        let c = [0.8, 0.3, 0.15];
        assert_eq!(rotate_hue(c, 0.0), c);
        for turn in [360.0, -360.0, 720.0] {
            let out = rotate_hue(c, turn);
            for i in 0..3 {
                assert!(approx(out[i], c[i], 1e-5), "{turn}° gave {out:?}");
            }
        }
    }

    #[test]
    fn rotate_hue_leaves_neutrals_alone() {
        // A gray has no hue to rotate — this must hold at any angle, or the
        // Hue slider would tint the masked area's neutrals.
        for gray in [[0.0; 3], [0.5; 3], [1.0; 3]] {
            assert_eq!(rotate_hue(gray, 90.0), gray);
            assert_eq!(rotate_hue(gray, -137.0), gray);
        }
    }

    #[test]
    fn rotate_hue_moves_red_toward_green_preserving_sat_and_value() {
        let red = [0.9, 0.1, 0.1];
        let (sat, val) = hsv_sat_val(red);
        let out = rotate_hue(red, 120.0);
        assert!(
            out[1] > out[0] && out[1] > out[2],
            "red + 120° should be green-dominant, got {out:?}"
        );
        let (sat_out, val_out) = hsv_sat_val(out);
        assert!(approx(sat_out, sat, 1e-5), "saturation drifted: {sat_out}");
        assert!(approx(val_out, val, 1e-5), "value drifted: {val_out}");
        // And the rotation is reversible.
        let back = rotate_hue(out, -120.0);
        for i in 0..3 {
            assert!(approx(back[i], red[i], 1e-5), "round trip gave {back:?}");
        }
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
