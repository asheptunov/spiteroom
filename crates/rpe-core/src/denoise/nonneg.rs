//! Removes negative channels without changing brightness or hue.

/// Project camera RGB onto `[0, +inf)^3` while preserving neutralized luminance
/// and hue, computing the desaturation factor from `y_guide` when provided so
/// 1-px luminance noise does not trigger alternating chroma desaturation (#683).
#[inline]
pub(crate) fn project_nonneg_guided(cam: [f32; 3], wb: [f32; 2], y_guide: f32) -> [f32; 3] {
    if cam[0] >= 0.0 && cam[1] >= 0.0 && cam[2] >= 0.0 {
        return cam;
    }
    let rn = cam[0] * wb[0];
    let g = cam[1];
    let bn = cam[2] * wb[1];
    let y = (rn + 2.0 * g + bn) * 0.25;
    if y <= 0.0 {
        return [0.0; 3];
    }
    let min_c = rn.min(g).min(bn);
    let y_ref = y.max(y_guide.max(0.0));
    let t = (y_ref / (y_ref - min_c)).clamp(0.0, 1.0);
    [
        ((y + t * (rn - y)) / wb[0]).max(0.0),
        (y + t * (g - y)).max(0.0),
        ((y + t * (bn - y)) / wb[1]).max(0.0),
    ]
}

#[cfg(test)]
#[inline]
pub(crate) fn project_nonneg(cam: [f32; 3], wb: [f32; 2]) -> [f32; 3] {
    let y = (cam[0] * wb[0] + 2.0 * cam[1] + cam[2] * wb[1]) * 0.25;
    project_nonneg_guided(cam, wb, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_nonneg_preserves_luminance_and_hue() {
        let wb = [2.0, 1.5];
        // Neutralized: rn=0.04, g=0.005, bn=-0.02 => y=0.0075 > 0.
        let cam = [0.04 / wb[0], 0.005, -0.02 / wb[1]];
        let out = project_nonneg(cam, wb);
        assert!(out.iter().all(|&v| v >= 0.0));
        let (rn, g, bn) = (out[0] * wb[0], out[1], out[2] * wb[1]);
        let y_out = (rn + 2.0 * g + bn) * 0.25;
        assert!((y_out - 0.0075).abs() < 1e-6, "luminance drifted: {y_out}");
        // Blue hit 0 and (rn-y)/(bn-y) ratio is preserved exactly.
        assert!(bn.abs() < 1e-6);
        let orig_ratio = (0.04 - 0.0075) / (-0.02 - 0.0075);
        let new_ratio = (rn - y_out) / (bn - y_out);
        assert!(
            (orig_ratio - new_ratio).abs() < 1e-5,
            "hue shifted: {orig_ratio} vs {new_ratio}"
        );
        // Non-positive luminance clamps to pure black.
        assert_eq!(project_nonneg([-0.01, -0.02, 0.01], wb), [0.0; 3]);
    }
}
