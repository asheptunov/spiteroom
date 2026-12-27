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

/// `None` when no pixel of cell `(ix, iy)` needs clamping.
pub(in crate::denoise) fn cell(
    p: &DenoisePlanes,
    planes: [&[f32]; 2],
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
    let mut pts = [(0.0f32, 0.0f32, 0.0f32); 8];
    for (slot, (cx, cy)) in pts.iter_mut().zip(offsets) {
        let k = cy * p.qw + cx;
        *slot = (p.y[k], planes[0][k], planes[1][k]);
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
    let (yd0, yd1) = (pts[0].0.max(0.0) + eps, pts[1].0.max(0.0) + eps);
    let (yb0, yb1) = (pts[6].0.max(0.0) + eps, pts[7].0.max(0.0) + eps);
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
