//! Native X-Trans Color at strong brightness transitions (#480).
//! The reduced preview filters the already reconstructed pixel grid directly.
//! Only native Color interpolates six-pixel blocks on a four-pixel grid.
use super::{chroma::EdgeGuard, DenoiseApply, DenoisePlanes, SCALE};

impl DenoiseApply<'_> {
    pub(crate) fn align_xtrans(&mut self, box_head: bool) {
        // The guide block centered at +2.5 overlaps its neighbors. An
        // edge-aware sample is centered on the photosite. Standard X-Trans
        // averages [x-3, x+2], so its own center is half a pixel earlier.
        if let Some(guard) = &mut self.edge_guard {
            guard.xtrans_center = Some(if box_head { 3. } else { 2.5 });
        }
    }
}

impl EdgeGuard {
    pub(super) fn align_target(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        luma: f32,
        chroma: [&[f32]; 2],
        original: [f32; 2],
    ) -> [f32; 2] {
        let Some(center) = self.xtrans_center else {
            return original;
        };
        let taps = |center: f32| {
            let axis = |offset: usize, count: usize| {
                let u = ((offset as f32 - center) / SCALE as f32).clamp(0., (count - 1) as f32);
                let lo = u as usize;
                (lo, (lo + 1).min(count - 1), u - lo as f32)
            };
            let (left, right, u) = axis(x - p.x0, p.qw);
            let (top, bottom, v) = axis(y - p.y0, p.qh);
            [
                (top * p.qw + left, (1. - u) * (1. - v)),
                (top * p.qw + right, u * (1. - v)),
                (bottom * p.qw + left, (1. - u) * v),
                (bottom * p.qw + right, u * v),
            ]
        };
        // A smooth transition preserves the existing filter on flats and
        // does not switch at block boundaries. Use the same brightness
        // tolerance as the Color edge guard. Each X-Trans guide block
        // averages at least eight samples per channel. Detect the mismatch
        // at the original location, including any brighter taps omitted
        // after alignment.
        let l = luma.max(0.);
        let limit = (0.16 * l + 0.01).powi(2) + self.variance(l) / 8.;
        let energy = taps(1.5)
            .iter()
            .map(|&(i, w)| w * (p.y[i] - luma).powi(2))
            .sum::<f32>();
        if energy <= limit {
            return original;
        }
        let mix = crate::render::smoothstep(limit, 4. * limit, energy);
        let taps = taps(center);
        let sample = |plane: &[f32]| taps.iter().map(|&(i, w)| w * plane[i]).sum::<f32>();
        // Linear Cr and Cb rise with brightness even for a constant tint.
        // Bring a brighter guide down to native Y without amplifying either
        // component. Regularize the ratio near black with the absolute
        // brightness tolerance from the edge guard.
        let guide = sample(&p.y).max(0.);
        let floor = 0.01_f32.powi(2);
        let scale = ((l * guide + floor) / (guide * guide + floor)).min(1.);
        std::array::from_fn(|i| original[i] + mix * (sample(chroma[i]) * scale - original[i]))
    }
}
