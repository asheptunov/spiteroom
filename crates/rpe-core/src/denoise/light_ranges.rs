//! Precomputed luminance extrema around guide cells for native Color NR.
//! Legacy edits use sparse compass rings (`RADII`); revised edits (`smooth_halo_guard`)
//! use exact 4×4 supercell sliding min/max (radius 6 supercells = ±96 full-res px)
//! to eliminate blind spots while staying under 2 MiB even on 50 MP exports.
use super::{is_cancelled, AtomicBool, DenoiseApply, DenoisePlanes, SCALE};
use rayon::prelude::*;
use std::collections::VecDeque;

const MAX_CELLS: usize = 2 * 1024 * 1024 / size_of::<[f32; 2]>();
const RADII: [usize; 4] = [2, 5, 10, 16];
const SUPER: usize = 4;
const SUPER_RADIUS: usize = 6;

pub(super) struct LightRanges {
    origin: (usize, usize),
    stride: usize,
    rows: usize,
    cells: Vec<[f32; 2]>,
    supercell: bool,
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

#[inline]
fn supercell_extrema(p: &DenoisePlanes, sx: usize, sy: usize) -> [f32; 2] {
    let x0 = sx * SUPER;
    let y0 = sy * SUPER;
    let x1 = (x0 + SUPER).min(p.qw);
    let y1 = (y0 + SUPER).min(p.qh);
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    for y in y0..y1 {
        let row = &p.y[y * p.qw..][..p.qw];
        for &v in &row[x0..x1] {
            if v < low {
                low = v;
            }
            if v > high {
                high = v;
            }
        }
    }
    [low, high]
}

fn slide_extrema(
    input: &[[f32; 2]],
    radius: usize,
    out_start: usize,
    out_len: usize,
    out: &mut [[f32; 2]],
    min_q: &mut VecDeque<usize>,
    max_q: &mut VecDeque<usize>,
) {
    min_q.clear();
    max_q.clear();
    let n = input.len();
    let mut added = 0usize;
    for (k, slot) in out.iter_mut().enumerate().take(out_len) {
        let center = out_start + k;
        let hi = (center + radius).min(n - 1);
        while added <= hi {
            let [lo_v, hi_v] = input[added];
            while min_q.back().is_some_and(|&j| input[j][0] >= lo_v) {
                min_q.pop_back();
            }
            min_q.push_back(added);
            while max_q.back().is_some_and(|&j| input[j][1] <= hi_v) {
                max_q.pop_back();
            }
            max_q.push_back(added);
            added += 1;
        }
        let lo = center.saturating_sub(radius);
        while min_q.front().is_some_and(|&j| j < lo) {
            min_q.pop_front();
        }
        while max_q.front().is_some_and(|&j| j < lo) {
            max_q.pop_front();
        }
        *slot = [
            input[*min_q.front().unwrap()][0],
            input[*max_q.front().unwrap()][1],
        ];
    }
}

fn build_sparse(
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
        supercell: false,
    }))
}

fn build_box(
    p: &DenoisePlanes,
    (x, y): (usize, usize),
    width: usize,
    height: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Option<LightRanges>> {
    let sw = p.qw.div_ceil(SUPER);
    let sh = p.qh.div_ceil(SUPER);
    let qx0 = x / SCALE;
    let qy0 = y / SCALE;
    let qx1 = (x + width).div_ceil(SCALE).min(p.qw);
    let qy1 = (y + height).div_ceil(SCALE).min(p.qh);
    if qx0 >= qx1 || qy0 >= qy1 {
        return Some(None);
    }
    let sx0 = qx0 / SUPER;
    let sy0 = qy0 / SUPER;
    let stride = qx1.div_ceil(SUPER) - sx0;
    let rows = qy1.div_ceil(SUPER) - sy0;
    if stride == 0 || rows == 0 || rows > MAX_CELLS / stride {
        return Some(None);
    }
    let in_x0 = sx0.saturating_sub(SUPER_RADIUS);
    let in_x1 = (sx0 + stride + SUPER_RADIUS).min(sw);
    let in_y0 = sy0.saturating_sub(SUPER_RADIUS);
    let in_y1 = (sy0 + rows + SUPER_RADIUS).min(sh);
    let in_w = in_x1 - in_x0;
    let in_h = in_y1 - in_y0;

    let mut horiz = vec![[0.; 2]; in_h * stride];
    horiz
        .par_chunks_mut(stride)
        .enumerate()
        .try_for_each(|(rj, out_row)| {
            if is_cancelled(cancel) {
                return None;
            }
            let sy = in_y0 + rj;
            let mut row_sc = Vec::with_capacity(in_w);
            for ri in 0..in_w {
                row_sc.push(supercell_extrema(p, in_x0 + ri, sy));
            }
            let mut min_q = VecDeque::with_capacity(2 * SUPER_RADIUS + 2);
            let mut max_q = VecDeque::with_capacity(2 * SUPER_RADIUS + 2);
            slide_extrema(
                &row_sc,
                SUPER_RADIUS,
                sx0 - in_x0,
                stride,
                out_row,
                &mut min_q,
                &mut max_q,
            );
            Some(())
        })?;
    if is_cancelled(cancel) {
        return None;
    }

    let mut cells = vec![[0.; 2]; rows * stride];
    let mut col_in = vec![[0.; 2]; in_h];
    let mut col_out = vec![[0.; 2]; rows];
    let mut min_q = VecDeque::with_capacity(2 * SUPER_RADIUS + 2);
    let mut max_q = VecDeque::with_capacity(2 * SUPER_RADIUS + 2);
    for i in 0..stride {
        if i % 32 == 0 && is_cancelled(cancel) {
            return None;
        }
        for (rj, slot) in col_in.iter_mut().enumerate() {
            *slot = horiz[rj * stride + i];
        }
        slide_extrema(
            &col_in,
            SUPER_RADIUS,
            sy0 - in_y0,
            rows,
            &mut col_out,
            &mut min_q,
            &mut max_q,
        );
        for (j, &val) in col_out.iter().enumerate() {
            cells[j * stride + i] = val;
        }
    }
    (!is_cancelled(cancel)).then_some(Some(LightRanges {
        origin: (sx0, sy0),
        stride,
        rows,
        cells,
        supercell: true,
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
        let ranges = if guard.smooth_halo_guard {
            build_box(self.planes, origin, width, height, cancel)?
        } else {
            build_sparse(self.planes, origin, width, height, cancel)?
        };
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
    supercell: bool,
) -> f32 {
    if let Some(ranges) = ranges.filter(|r| r.supercell == supercell) {
        let (gx, gy) = if supercell {
            (x / SUPER, y / SUPER)
        } else {
            (x, y)
        };
        let i = gx.wrapping_sub(ranges.origin.0);
        let j = gy.wrapping_sub(ranges.origin.1);
        if i < ranges.stride && j < ranges.rows {
            let [low, high] = ranges.cells[j * ranges.stride + i];
            if low <= high {
                return (low - l).powi(2).max((high - l).powi(2));
            }
        }
    }
    if supercell {
        let (sx, sy) = (x / SUPER, y / SUPER);
        let sw = p.qw.div_ceil(SUPER);
        let sh = p.qh.div_ceil(SUPER);
        let x0 = sx.saturating_sub(SUPER_RADIUS) * SUPER;
        let y0 = sy.saturating_sub(SUPER_RADIUS) * SUPER;
        let x1 = ((sx + SUPER_RADIUS + 1).min(sw) * SUPER).min(p.qw);
        let y1 = ((sy + SUPER_RADIUS + 1).min(sh) * SUPER).min(p.qh);
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for ry in y0..y1 {
            let row = &p.y[ry * p.qw..][..p.qw];
            for &v in &row[x0..x1] {
                if v < low {
                    low = v;
                }
                if v > high {
                    high = v;
                }
            }
        }
        return (low - l).powi(2).max((high - l).powi(2));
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

    fn pass(p: &DenoisePlanes, amount: f32, smooth: bool, halo_guard: bool) -> DenoiseApply<'_> {
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        edit.smooth_edge_support = smooth;
        edit.smooth_halo_guard = halo_guard;
        let c = Calibration::default();
        DenoiseApply::prepare(p, amount, 0., &c, None)
            .unwrap()
            .tune_color(Some(200), Tuning::new(&edit, None), &c, None)
            .unwrap()
    }

    #[test]
    fn extrema_match_direct_search_even_at_cropped_and_clamped_edges() {
        let p = guide();
        for halo_guard in [false, true] {
            for (origin, w, h) in [((0, 0), 179, 131), ((39, 11), 73, 65), ((178, 130), 1, 1)] {
                let mut cached = pass(&p, 25., true, halo_guard);
                cached.prepare_light_ranges(origin, w, h, None).unwrap();
                let ranges = cached
                    .edge_guard
                    .as_ref()
                    .unwrap()
                    .ranges
                    .as_deref()
                    .unwrap();
                assert_eq!(ranges.cells.len(), ranges.stride * ranges.rows);
                if !halo_guard {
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
                            let direct =
                                peak_distance(None, &p, i, j, l, f32::INFINITY, halo_guard);
                            let fast =
                                peak_distance(Some(ranges), &p, i, j, l, f32::INFINITY, halo_guard);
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
        for halo_guard in [false, true] {
            for amount in [20., 25., 26., 60.] {
                let direct = pass(&p, amount, true, halo_guard);
                let mut cached = pass(&p, amount, true, halo_guard);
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
        let mut cached = pass(&p, 25., true, false);
        let cancelled = AtomicBool::new(true);
        assert!(cached
            .prepare_light_ranges((0, 0), 179, 131, Some(&cancelled))
            .is_none());
        assert!(cached.edge_guard.as_ref().unwrap().ranges.is_none());
        cached
            .prepare_light_ranges((0, 0), 2049, 2048, None)
            .unwrap();
        assert!(cached.edge_guard.as_ref().unwrap().ranges.is_none());
        let mut boxed = pass(&p, 25., true, true);
        assert!(boxed
            .prepare_light_ranges((0, 0), 179, 131, Some(&cancelled))
            .is_none());
        assert!(boxed.edge_guard.as_ref().unwrap().ranges.is_none());
        for mut skipped in [pass(&p, 0., true, true), pass(&p, 25., false, true)] {
            skipped
                .prepare_light_ranges((0, 0), 179, 131, None)
                .unwrap();
            assert!(skipped.edge_guard.as_ref().unwrap().ranges.is_none());
        }
    }
}
