//! Luminance-preserving high-contrast edge defringing for V2 Color NR (#660).
//! Clamps 1–3 px optical lateral/axial CA fringes along high-contrast luminance
//! boundaries into the normalized chromaticity interval spanned by the 2 darkest
//! and 2 brightest pure surrounding quarter-res cells (`±4 px` away), keeping
//! pixel luminance `l` strictly constant so no 2 px luma stippling is possible.
use super::super::DenoisePlanes;
use crate::render::smoothstep;

/// The clamp for every pixel of one cell on a strong edge.
pub(in crate::denoise) struct Fringe {
    /// Brighter pixels are point lights and stay untouched.
    max_l: f32,
    eps: f32,
    pull: f32,
    /// Lowest and highest `Cr / Y` and `Cb / Y` around the cell.
    cr: [f32; 2],
    cb: [f32; 2],
}

/// Relative luminance ratio edge stop for the V2 chroma pyramid and bilateral
/// upsampler (#683). Lets moderate-contrast creases (ratio < 1.8) denoise
/// smoothly like flat regions while hard-stopping bright-to-dark halo bleed
/// across high-contrast boundaries (ratio >= 3.2).
#[inline]
pub(in crate::denoise) fn ratio_stop(y_a: f32, y_b: f32, sigma_y: f32) -> f32 {
    let a = y_a.max(0.0);
    let b = y_b.max(0.0);
    let e = 0.002 + 0.8 * sigma_y;
    let r = (a.max(b) + e) / (a.min(b) + e);
    1.0 - smoothstep(1.8, 3.2, r)
}

/// Scale diffused linear chroma `[cr, cb]` from its source luminance `y_bar`
/// down to the Nyquist-zero binomial luminance guide `y_guide` using a smooth
/// noise dead zone `y_eff = y_guide + 0.375 * sigma_y` (#675, #683).
#[inline]
pub(in crate::denoise) fn scale_chroma(
    chroma: [f32; 2],
    y_guide: f32,
    y_bar: f32,
    sigma_y: f32,
) -> [f32; 2] {
    let yp = y_guide.max(0.0);
    let yb = y_bar.max(0.0);
    let y_eff = yp + 0.50 * sigma_y;
    if yb <= y_eff {
        return chroma;
    }
    let e = (0.25 * sigma_y).max(2e-4);
    let e2 = e * e;
    let ratio = ((y_eff * yb + e2) / (yb * yb + e2)).min(1.0);
    [chroma[0] * ratio, chroma[1] * ratio]
}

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

/// `None` when no pixel of cell `(ix, iy)` needs clamping.
pub(in crate::denoise) fn cell(
    p: &DenoisePlanes,
    planes: [&[f32]; 2],
    y_bar: Option<&[f32]>,
    ix: usize,
    iy: usize,
) -> Option<Fringe> {
    let planes_h = (planes[0].len() / p.qw).min(p.qh);
    if ix == 0 || ix + 1 >= p.qw || iy == 0 || iy + 1 >= planes_h {
        return None;
    }
    let offsets = [
        (ix - 1, iy - 1),
        (ix, iy - 1),
        (ix + 1, iy - 1),
        (ix - 1, iy),
        (ix + 1, iy),
        (ix - 1, iy + 1),
        (ix, iy + 1),
        (ix + 1, iy + 1),
    ];
    let y_src = y_bar.unwrap_or(&p.y);
    let mut pts = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); 8];
    for (slot, (cx, cy)) in pts.iter_mut().zip(offsets) {
        let k = cy * p.qw + cx;
        *slot = (p.y[k], planes[0][k], planes[1][k], y_src[k]);
    }
    pts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let y_lo = 0.5 * (pts[0].0 + pts[1].0);
    let y_hi = 0.5 * (pts[6].0 + pts[7].0);
    let y_ref = y_hi.max(0.02);
    let ratio_w = smoothstep(1.8, 3.5, y_hi / (y_lo.max(0.0) + 0.005));
    let step_w = smoothstep(0.12 * y_ref, 0.40 * y_ref, y_hi - y_lo) * ratio_w;
    if step_w <= 0.0 {
        return None;
    }
    let eps = 0.004 * y_ref + 1e-4;
    // Divide filtered chroma by its diffused source luminance y_bar so leaked
    // bright chroma into a dark cell does not inflate Cr/Y (#675).
    let (yd0, yd1) = (pts[0].3.max(0.0) + eps, pts[1].3.max(0.0) + eps);
    let (yb0, yb1) = (pts[6].3.max(0.0) + eps, pts[7].3.max(0.0) + eps);
    let rr_dk = 0.5 * (pts[0].1 / yd0 + pts[1].1 / yd1);
    let rr_br = 0.5 * (pts[6].1 / yb0 + pts[7].1 / yb1);
    let rb_dk = 0.5 * (pts[0].2 / yd0 + pts[1].2 / yd1);
    let rb_br = 0.5 * (pts[6].2 / yb0 + pts[7].2 / yb1);
    let dark_sat = rr_dk.abs().max(rb_dk.abs());
    let neutral_dark = 1.0 - smoothstep(0.45, 0.95, dark_sat);
    let pull = 0.90 * step_w * neutral_dark;
    (pull > 0.0).then(|| Fringe {
        max_l: y_hi * 1.15,
        eps,
        pull,
        cr: [rr_dk.min(rr_br), rr_dk.max(rr_br)],
        cb: [rb_dk.min(rb_br), rb_dk.max(rb_br)],
    })
}

impl Fringe {
    #[inline]
    pub(in crate::denoise) fn clamp(&self, l: f32, out: [f32; 2]) -> [f32; 2] {
        if l > self.max_l {
            return out;
        }
        let yi = l.max(0.0) + self.eps;
        let pull = |v: f32, [lo, hi]: [f32; 2]| v + self.pull * (v.clamp(lo * yi, hi * yi) - v);
        [pull(out[0], self.cr), pull(out[1], self.cb)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::Calibration;

    fn clamp_edge_fringe(
        p: &DenoisePlanes,
        planes: [&[f32]; 2],
        x: usize,
        y: usize,
        l: f32,
        out: [f32; 2],
    ) -> [f32; 2] {
        cell(p, planes, None, x / 4, y / 4).map_or(out, |f| f.clamp(l, out))
    }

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

    #[test]
    fn ratio_stop_passes_moderate_creases_and_blocks_high_contrast_boundaries() {
        // 1.5x moderate crease (e.g. fabric fold): ratio_stop stays 1.0
        assert!(
            ratio_stop(0.20, 0.30, 0.01) > 0.99,
            "1.5x crease should denoise freely"
        );
        // 10x bright-to-dark boundary (e.g. eye rim): ratio_stop drops to 0.0
        assert!(
            ratio_stop(0.02, 0.40, 0.005) < 0.01,
            "10x boundary must hard-stop halo bleed"
        );
        // Smooth noise dead zone in scale_chroma has no hard cliff
        let a = scale_chroma([0.1, 0.0], 0.10, 0.105, 0.01)[0];
        let b = scale_chroma([0.1, 0.0], 0.10, 0.106, 0.01)[0];
        assert!((a - b).abs() < 0.01, "scale_chroma jumped: {a} -> {b}");
    }

    #[test]
    fn clamps_optical_edge_fringe_while_preserving_point_lights_and_saturated_edges() {
        let c = Calibration::default();
        // High-contrast neutral step: dark sky (0.04) left of x=32, bright neutral (0.50) right.
        let p = DenoisePlanes::build(
            (0, 0, 64, 64),
            [1.0, 1.0],
            &c,
            |x, _| {
                if x >= 32 {
                    [0.50, 0.50, 0.50]
                } else {
                    [0.04, 0.04, 0.04]
                }
            },
            None,
        )
        .unwrap();
        let planes = [&p.default_cr[..], &p.default_cb[..]];
        // Strong blue optical CA fringe right on the dark side of the boundary (x=31, l=0.06).
        let clamped = clamp_edge_fringe(&p, planes, 31, 32, 0.06, [0.0, 0.08]);
        assert!(
            clamped[1] < 0.015,
            "blue edge fringe should be strongly suppressed, got {clamped:?}"
        );
        // Bright point light above the surround (l=0.90 > 0.50 * 1.15) stays untouched.
        let light = clamp_edge_fringe(&p, planes, 31, 32, 0.90, [0.15, -0.05]);
        assert_eq!(light, [0.15, -0.05]);
        // Saturated dark red object next to bright white stays untouched (neutral_dark == 0).
        let sat_p = DenoisePlanes::build(
            (0, 0, 64, 64),
            [1.0, 1.0],
            &c,
            |x, _| {
                if x >= 32 {
                    [0.50, 0.50, 0.50]
                } else {
                    [0.12, 0.02, 0.02]
                }
            },
            None,
        )
        .unwrap();
        let sat_planes = [&sat_p.default_cr[..], &sat_p.default_cb[..]];
        let preserved = clamp_edge_fringe(&sat_p, sat_planes, 31, 32, 0.045, [0.075, -0.025]);
        assert_eq!(preserved, [0.075, -0.025]);
    }
}
