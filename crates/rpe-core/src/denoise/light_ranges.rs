//! Precomputed luminance extrema around guide cells for native Color NR.
use super::{is_cancelled, AtomicBool, DenoiseApply, DenoisePlanes, SCALE};
use rayon::prelude::*;

const MAX_CELLS: usize = 2 * 1024 * 1024 / size_of::<[f32; 2]>();
const RADII: [usize; 4] = [2, 5, 10, 16];

pub(super) struct LightRanges {
    origin: (usize, usize),
    stride: usize,
    rows: usize,
    cells: Vec<[f32; 2]>,
}

#[inline]
fn ring(p: &DenoisePlanes, x: usize, y: usize, radius: usize) -> [usize; 8] {
    let left = x.saturating_sub(radius);
    let right = (x + radius).min(p.qw - 1);
    let above = y.saturating_sub(radius) * p.qw;
    let below = (y + radius).min(p.qh - 1) * p.qw;
    [
        y * p.qw + left,
        y * p.qw + right,
        above + x,
        below + x,
        above + left,
        above + right,
        below + left,
        below + right,
    ]
}

fn build(
    p: &DenoisePlanes,
    (x, y): (usize, usize),
    width: usize,
    height: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Option<LightRanges>> {
    let (x0, y0) = (x / SCALE, y / SCALE);
    let stride = (x + width).div_ceil(SCALE) - x0;
    let rows = (y + height).div_ceil(SCALE) - y0;
    if stride == 0 || rows == 0 || rows > MAX_CELLS / stride {
        return Some(None);
    }
    let mut cells = vec![[0.; 2]; rows * stride];
    cells
        .par_chunks_mut(stride)
        .enumerate()
        .try_for_each(|(j, row)| {
            if is_cancelled(cancel) {
                return None;
            }
            for (i, cell) in row.iter_mut().enumerate() {
                let mut low = f32::INFINITY;
                let mut high = f32::NEG_INFINITY;
                for r in RADII {
                    for k in ring(p, x0 + i, y0 + j, r) {
                        let value = p.y[k];
                        if value < low {
                            low = value;
                        }
                        if value > high {
                            high = value;
                        }
                    }
                }
                *cell = [low, high];
            }
            Some(())
        })?;
    Some(Some(LightRanges {
        origin: (x0, y0),
        stride,
        rows,
        cells,
    }))
}

impl DenoiseApply<'_> {
    pub(crate) fn prepare_light_ranges(
        &mut self,
        origin: (usize, usize),
        width: usize,
        height: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        let Some(guard) = self.edge_guard.as_mut() else {
            return Some(());
        };
        if !guard.smooth_edge_support || self.color_strength <= 0. {
            return Some(());
        }
        let ranges = build(self.planes, origin, width, height, cancel)?;
        guard.ranges = ranges.map(Box::new);
        Some(())
    }
}

/// Match cached `LightRanges` bit-for-bit when `ranges` is absent.
#[inline]
pub(super) fn peak_distance(
    ranges: Option<&LightRanges>,
    p: &DenoisePlanes,
    x: usize,
    y: usize,
    l: f32,
    threshold: f32,
) -> f32 {
    if let Some(ranges) = ranges {
        let i = x.wrapping_sub(ranges.origin.0);
        let j = y.wrapping_sub(ranges.origin.1);
        if i < ranges.stride && j < ranges.rows {
            let [low, high] = ranges.cells[j * ranges.stride + i];
            if low <= high {
                return (low - l).powi(2).max((high - l).powi(2));
            }
        }
    }
    let mut peak = 0.0_f32;
    for radius in RADII {
        for k in ring(p, x, y, radius) {
            let distance = (p.y[k] - l).powi(2);
            if distance > threshold {
                return distance;
            }
            peak = peak.max(distance);
        }
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::super::Tuning;
    use super::*;
    use crate::{calibration::Calibration, DevelopSettings};

    fn guide() -> DenoisePlanes {
        DenoisePlanes::build(
            (5, 3, 179, 131),
            [1.1, 1.4],
            &Calibration::default(),
            |x, y| {
                let l = ((23 * (x / 4) + 7 * (y / 4)) % 89) as f32 / 105. - 0.12;
                [l + 0.07, l, l - 0.03]
            },
            None,
        )
        .unwrap()
    }

    fn pass(p: &DenoisePlanes, amount: f32, smooth: bool) -> DenoiseApply<'_> {
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        edit.smooth_edge_support = smooth;
        edit.smooth_halo_guard = false;
        let c = Calibration::default();
        DenoiseApply::prepare(p, amount, 0., &c, None)
            .unwrap()
            .tune_color(Some(200), Tuning::new(&edit, None), &c, None)
            .unwrap()
    }

    #[test]
    fn extrema_match_direct_search_even_at_cropped_and_clamped_edges() {
        let p = guide();
        {
            for (origin, w, h) in [((0, 0), 179, 131), ((39, 11), 73, 65), ((178, 130), 1, 1)] {
                let mut cached = pass(&p, 25., true);
                cached.prepare_light_ranges(origin, w, h, None).unwrap();
                let ranges = cached
                    .edge_guard
                    .as_ref()
                    .unwrap()
                    .ranges
                    .as_deref()
                    .unwrap();
                assert_eq!(ranges.cells.len(), ranges.stride * ranges.rows);
                {
                    assert_eq!(
                        ranges.stride,
                        (origin.0 + w).div_ceil(SCALE) - origin.0 / SCALE
                    );
                    assert_eq!(
                        ranges.rows,
                        (origin.1 + h).div_ceil(SCALE) - origin.1 / SCALE
                    );
                }
                for j in 0..p.qh {
                    for i in 0..p.qw {
                        for l in [-0.125, 0., 0.1, 0.75, 1.5] {
                            let direct = peak_distance(None, &p, i, j, l, f32::INFINITY);
                            let fast = peak_distance(Some(ranges), &p, i, j, l, f32::INFINITY);
                            assert_eq!(direct.to_bits(), fast.to_bits());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unchanged_camera_colors_at_default_and_strong_settings() {
        let p = guide();
        {
            for amount in [20., 25., 26., 60.] {
                let direct = pass(&p, amount, true);
                let mut cached = pass(&p, amount, true);
                cached.prepare_light_ranges((3, 5), 176, 126, None).unwrap();
                for y in 5..131 {
                    for x in 3..179 {
                        let l = p.y[(y / SCALE) * p.qw + x / SCALE];
                        let cam = [l * 0.93, l, l * 0.83];
                        assert_eq!(
                            cached.apply_relative(x, y, cam).map(f32::to_bits),
                            direct.apply_relative(x, y, cam).map(f32::to_bits)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn bounded_per_pass_storage_and_cancellation() {
        let p = guide();
        let mut cached = pass(&p, 25., true);
        let cancelled = AtomicBool::new(true);
        assert!(cached
            .prepare_light_ranges((0, 0), 179, 131, Some(&cancelled))
            .is_none());
        assert!(cached.edge_guard.as_ref().unwrap().ranges.is_none());
        cached
            .prepare_light_ranges((0, 0), 2049, 2048, None)
            .unwrap();
        assert!(cached.edge_guard.as_ref().unwrap().ranges.is_none());
        for mut skipped in [pass(&p, 0., true), pass(&p, 25., false)] {
            skipped
                .prepare_light_ranges((0, 0), 179, 131, None)
                .unwrap();
            assert!(skipped.edge_guard.as_ref().unwrap().ranges.is_none());
        }
    }
}
