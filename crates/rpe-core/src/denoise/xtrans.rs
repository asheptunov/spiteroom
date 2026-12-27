//! Native X-Trans Color at strong brightness transitions (#480).
//! The reduced preview filters the already reconstructed pixel grid directly.
//! Only native Color interpolates six-pixel blocks on a four-pixel grid.
use super::{chroma::EdgeGuard, DenoiseApply, DenoisePlanes, SCALE};

pub(super) struct Grid {
    pub(super) center: f32,
    pub(super) signed_dims: Option<(usize, usize)>,
}

// A signed guide moves the last 6x6 block inward to keep it fully
// inside the active image. The final interval can be 1 to 4 pixels long.
// When two filtered entries represent the same center, clamp to the
// first one so the interpolation stays continuous at that endpoint.
pub(super) fn axis(
    offset: usize,
    count: usize,
    center: f32,
    extent: Option<usize>,
) -> (usize, usize, f32) {
    let u = ((offset as f32 - center) / SCALE as f32).clamp(0., (count - 1) as f32);
    let lo = u as usize;
    if let Some(size) = extent {
        let last = size.saturating_sub(6);
        let start = lo * SCALE;
        if start >= last {
            let i = last.div_ceil(SCALE);
            return (i, i, 0.);
        }
        if last - start < SCALE {
            let t = (offset as f32 - center - start as f32) / (last - start) as f32;
            return (lo, lo + 1, t.clamp(0., 1.));
        }
    }
    (lo, (lo + 1).min(count - 1), u - lo as f32)
}

/// Reduce the color of a block of brightness `block` for a darker pixel.
#[inline]
fn shade(color: [f32; 2], pixel: f32, block: f32) -> [f32; 2] {
    if block <= pixel {
        return color;
    }
    let e2 = 2e-4_f32 * 2e-4;
    let ratio = ((pixel * block + e2) / (block * block + e2)).min(1.);
    color.map(|c| c * ratio)
}

impl DenoiseApply<'_> {
    pub(crate) fn align_xtrans(&mut self, box_head: bool, signed_dims: Option<(usize, usize)>) {
        // The guide block centered at +2.5 overlaps its neighbors. An
        // edge-aware sample is centered on the photosite. Standard X-Trans
        // averages [x-3, x+2], so its own center is half a pixel earlier.
        if let Some(guard) = &mut self.edge_guard {
            guard.xtrans_grid = Some(Grid {
                center: if box_head { 3. } else { 2.5 },
                signed_dims,
            });
        }
    }
}

impl EdgeGuard {
    /// Position of a guide block's center from its first pixel.
    pub(super) fn grid_center(&self) -> f32 {
        self.xtrans_grid.as_ref().map_or(1.5, |g| g.center)
    }

    pub(super) fn align_target(
        &self,
        p: &DenoisePlanes,
        (x, y): (usize, usize),
        luma: f32,
        chroma: [&[f32]; 2],
        original: [f32; 2],
    ) -> [f32; 2] {
        let Some(grid) = &self.xtrans_grid else {
            return original;
        };
        let taps = |center: f32, dims: Option<(usize, usize)>| {
            let (left, right, u) = axis(x - p.x0, p.qw, center, dims.map(|d| d.0));
            let (top, bottom, v) = axis(y - p.y0, p.qh, center, dims.map(|d| d.1));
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
        let energy = taps(1.5, None)
            .iter()
            .map(|&(i, w)| w * (p.y[i] - luma).powi(2))
            .sum::<f32>();
        if energy <= limit {
            return original;
        }
        let mix = crate::render::smoothstep(limit, 4. * limit, energy);
        let taps = taps(grid.center, grid.signed_dims);
        let sample = |plane: &[f32]| taps.iter().map(|&(i, w)| w * plane[i]).sum::<f32>();
        let color = [sample(chroma[0]), sample(chroma[1])];
        let aligned = shade(color, luma.max(0.), sample(&p.y).max(0.));
        std::array::from_fn(|i| original[i] + mix * (aligned[i] - original[i]))
    }
}

// A four-pixel grid centered at +1.5 has eight exact phases per axis.
// Above the f32 half-pixel precision limit preserve the old rounding.
#[inline]
pub(super) fn guide_axis(offset: usize, count: usize) -> (usize, usize, f32) {
    if (offset | count) >= 1 << 23 {
        let u = ((offset as f32 - 1.5) / SCALE as f32).clamp(0., (count - 1) as f32);
        let lo = u as usize;
        return (lo, (lo + 1).min(count - 1), u - lo as f32);
    }
    let ticks = (2 * offset)
        .saturating_sub(3)
        .min((count - 1) * (2 * SCALE));
    let lo = ticks / (2 * SCALE);
    let t = (ticks % (2 * SCALE)) as u8 as f32 / (2 * SCALE) as f32;
    (lo, (lo + 1).min(count - 1), t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::Calibration;

    #[test]
    fn quarter_grid_matches_float_sampling_through_the_precision_limit() {
        for count in [1, 2, 37, 1500, (1 << 21) + 4, 1 << 23] {
            let boundary = 1 << 23;
            for offset in (0..(count * SCALE + 5).min(6010))
                .chain(boundary - 9..=boundary + 9)
                .chain([count * SCALE - 1, count * SCALE])
            {
                let u = ((offset as f32 - 1.5) / SCALE as f32).clamp(0., (count - 1) as f32);
                let i = u as usize;
                assert_eq!(
                    guide_axis(offset, count),
                    (i, (i + 1).min(count - 1), u - i as f32)
                );
            }
        }
    }

    #[test]
    fn last_taps_follow_the_centers_of_complete_blocks() {
        // Width 6000 ends with centers 5994.5 and 5996.5. The original
        // gate and unsigned diagnostic heads keep their four-pixel pitch.
        assert_eq!(axis(5996, 1500, 2.5, Some(6000)), (1498, 1499, 0.75));
        assert_eq!(axis(5996, 1500, 3., Some(6000)), (1498, 1499, 0.5));
        assert_eq!(axis(5996, 1500, 2.5, None), (1498, 1499, 0.375));
        assert_eq!(axis(5996, 1500, 1.5, None), (1498, 1499, 0.625));
    }

    #[test]
    fn both_axes_reproduce_linear_ramps_through_every_final_interval() {
        let calib = Calibration::default();
        for w in 20..24 {
            for h in 12..16 {
                // A nonzero active origin and different horizontal and
                // vertical remainders expose crossed axes and crop offsets.
                let p = DenoisePlanes::build((3, 7, w, h), [1.; 2], &calib, |_, _| [0.; 3], None)
                    .unwrap();
                let mut ramp = [Vec::new(), Vec::new()];
                for j in 0..p.qh {
                    for i in 0..p.qw {
                        for (v, (index, length)) in ramp.iter_mut().zip([(i, w), (j, h)]) {
                            // Deliberately distinct sentinel for a duplicate:
                            // the two filtered values can differ even if the
                            // raw blocks on which they are based coincide.
                            let last = length - 6;
                            v.push(if index > 0 && (index - 1) * SCALE >= last {
                                1000.
                            } else {
                                (index * SCALE).min(last) as f32
                            });
                        }
                    }
                }
                for box_head in [false, true] {
                    let mut pass = DenoiseApply::prepare(&p, 25., 0., &calib, None)
                        .unwrap()
                        .protect_color_edges(Some(100));
                    pass.align_xtrans(box_head, Some((w, h)));
                    let guard = pass.edge_guard.as_ref().unwrap();
                    let center = if box_head { 3. } else { 2.5 };
                    for y in 0..h {
                        for x in 0..w {
                            let actual = guard.align_target(
                                &p,
                                (3 + x, 7 + y),
                                1.,
                                [&ramp[0], &ramp[1]],
                                [0.; 2],
                            );
                            let expected = [
                                (x as f32 - center).clamp(0., (w - 6) as f32),
                                (y as f32 - center).clamp(0., (h - 6) as f32),
                            ];
                            for i in 0..2 {
                                assert!(
                                    (actual[i] - expected[i]).abs() < 1e-5,
                                    "{w}x{h} ({x},{y}) box {box_head}: {actual:?} vs {expected:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mismatch_uses_the_original_gate_even_at_the_final_center() {
        let calib = Calibration::default();
        let p = DenoisePlanes::build(
            (0, 0, 20, 20),
            [1.; 2],
            &calib,
            |x, _| [if x == 16 { 1. } else { 0. }; 3],
            None,
        )
        .unwrap();
        let mut pass = DenoiseApply::prepare(&p, 25., 0., &calib, None)
            .unwrap()
            .protect_color_edges(Some(100));
        for box_head in [false, true] {
            pass.align_xtrans(box_head, Some((20, 20)));
            let guard = pass.edge_guard.as_ref().unwrap();
            // At x=17 the aligned target sees only the final block. The
            // original footprint includes the darker previous block, so
            // its energy must still trigger the correction.
            assert_eq!(
                guard.align_target(&p, (17, 17), 1., [&p.y, &p.y], [0.; 2]),
                [1.; 2]
            );
        }
    }
}
