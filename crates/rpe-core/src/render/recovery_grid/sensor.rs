//! Read only the raw mosaic needed by an analysis tile and its border.
//! Every offset, including black levels, follows the sensor CFA phase.

use super::analysis::MAX_CELLS;
use super::{is_cancelled, AtomicBool, Bounds, Frame, Region, Rgb, CELL, CLIP_START, SHOULDER};

const SITES: usize = CELL * CELL;
const DISTANCES: [usize; 5] = [6, 12, 18, 24, 36];
// The furthest witness is 36 pixels away. Its CFA stencil needs 3 more.
const BORDER: usize = 39;
const PITCH: usize = MAX_CELLS * CELL + 2 * BORDER;

/// Offsets of the nearest photosites of one color in eight directions.
/// Retain opposing adjacent pairs as well, to recognize clipping along
/// a thin line. A single bright photosite on one side is insufficient.
#[derive(Clone, Copy, Default)]
struct Stencil {
    taps: [isize; 8],
    count: usize,
    pairs: [isize; 4],
    pair_count: usize,
}

impl Stencil {
    fn new(frame: &Frame, x: usize, y: usize, channel: usize) -> Self {
        // Shift by a complete period before using signed offsets.
        let matches =
            |i: i32, j: i32| frame.plane_at(x + (6 + i) as usize, y + (6 + j) as usize) == channel;
        let offset = |i: i32, j: i32| i as isize + j as isize * PITCH as isize;
        let mut result = Self::default();
        for (u, v) in [
            (1, 0),
            (1, 1),
            (0, 1),
            (-1, 1),
            (-1, 0),
            (-1, -1),
            (0, -1),
            (1, -1),
        ] {
            let mut best = 0;
            let mut score = i32::MAX;
            for i in -3..=3 {
                for j in -3..=3 {
                    let alignment = i * u + j * v;
                    if alignment <= 0 || !matches(i, j) {
                        continue;
                    }
                    // Prefer the closer sample, breaking ties by alignment.
                    let cost = 100 * (i * i + j * j) - alignment;
                    if cost < score {
                        score = cost;
                        best = offset(i, j);
                    }
                }
            }
            if best == 0 {
                // An unusual mosaic may have no sample in this direction.
                // The center belongs to a different channel.
                return Self::default();
            }
            if !result.taps[..result.count].contains(&best) {
                result.taps[result.count] = best;
                result.count += 1;
            }
        }
        for (i, j) in [(0, 1), (1, 0), (1, 1), (1, -1)] {
            if matches(-i, -j) && matches(i, j) {
                result.pairs[result.pair_count] = offset(i, j);
                result.pair_count += 1;
            }
        }
        result
    }

    #[inline]
    fn coverage(&self, values: &[f32], index: usize) -> f32 {
        if self.count == 0 {
            return 0.;
        }
        let mut level = 1f32;
        for &tap in &self.taps[..self.count] {
            level = level.min(values[index.wrapping_add_signed(tap)]);
            if level < CLIP_START {
                break;
            }
        }
        if level < 1. {
            for &tap in &self.pairs[..self.pair_count] {
                level = level.max(
                    values[index.wrapping_add_signed(tap)]
                        .min(values[index.wrapping_add_signed(-tap)]),
                );
            }
        }
        level
    }
}

pub(super) struct GridSensor<'a> {
    frame: &'a Frame<'a>,
    roi: Region,
    trigger: u16,
    bright: u32,
    planes: [usize; SITES],
    stencils: [[Stencil; 3]; SITES],
    pub(super) bound: f32,
}

impl<'a> GridSensor<'a> {
    pub(super) fn new(frame: &'a Frame<'a>, roi: Region, wb: Rgb, quantum: f32) -> Self {
        // Conservative thresholds for the quick raw-code scan. Invert
        // normalization by binary search to respect its exact f32 rounding.
        let code = |phase: usize, level: f32| {
            let (mut low, mut high) = (0u32, 65536u32);
            while low < high {
                let mid = (low + high) / 2;
                if (mid as f32 - frame.black[phase]).max(0.) * frame.inv_range[phase] >= level {
                    high = mid;
                } else {
                    low = mid + 1;
                }
            }
            low
        };
        let phases = 0..frame.black.len();
        let trigger = phases
            .clone()
            .map(|i| code(i, CLIP_START))
            .min()
            .unwrap_or(0)
            .min(65535) as u16;
        let bright = phases.map(|i| code(i, 0.97)).max().unwrap_or(65535);
        let site = |i: usize| (roi.x + i % CELL, roi.y + i / CELL);
        let planes = std::array::from_fn(|i| {
            let (x, y) = site(i);
            frame.plane_at(x, y)
        });
        let stencils = std::array::from_fn(|i| {
            let (x, y) = site(i);
            std::array::from_fn(|c| Stencil::new(frame, x, y, c))
        });

        // One sensor code can move the confidence envelope by at most
        // .0072 camera units. A large WB ratio can magnify a tiny change
        // in an opponent color, especially when few codes span the shoulder.
        let balance =
            wb.into_iter().fold(f32::INFINITY, f32::min) / wb.into_iter().fold(0., f32::max);
        let bound = (SHOULDER / quantum * 0.0072 * balance.sqrt()).min(1.);
        let bound = bound * balance.max(bound.sqrt());
        Self {
            frame,
            roi,
            trigger,
            bright,
            planes,
            stencils,
            bound,
        }
    }

    pub(super) fn dimensions(&self) -> (usize, usize) {
        (self.roi.width() / CELL, self.roi.height() / CELL)
    }

    fn raw_region(&self, cells: Region) -> Region {
        Region {
            x: self.roi.x + cells.x * CELL,
            y: self.roi.y + cells.y * CELL,
            end_x: self.roi.x + cells.end_x * CELL,
            end_y: self.roi.y + cells.end_y * CELL,
        }
    }

    /// Find an upper bound on the cells with usable evidence before
    /// normalizing the mosaic. No source of unclipped color means no lift.
    pub(super) fn candidates(&self, cells: Region, cancel: Option<&AtomicBool>) -> Option<Bounds> {
        let area = self.raw_region(cells);
        let mut hot = Bounds::default();
        let mut donor = false;
        for (row, y) in (area.y..area.end_y).step_by(CELL).enumerate() {
            if is_cancelled(cancel) {
                return None;
            }
            for (col, x) in (area.x..area.end_x).step_by(CELL).enumerate() {
                let mut max = 0u16;
                for line in y..y + CELL {
                    let i = line * self.frame.width + x;
                    for &v in &self.frame.samples[i..i + CELL] {
                        max = max.max(v);
                    }
                }
                donor |= u32::from(max) < self.bright;
                if max >= self.trigger {
                    hot.include(cells.x + col, cells.y + row);
                }
            }
        }
        Some(if donor { hot } else { Bounds::default() })
    }
}

pub(super) struct Patch {
    values: Vec<f32>,
    maxima: [f32; SITES],
}

impl Default for Patch {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            maxima: [0.; SITES],
        }
    }
}

impl Patch {
    pub(super) fn prepare(
        &mut self,
        sensor: &GridSensor,
        cells: Region,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        let area = sensor.raw_region(cells);
        self.values.resize(PITCH * PITCH, 0.);
        let frame = sensor.frame;
        let roi = sensor.roi;
        let start = area.x.saturating_sub(BORDER).max(roi.x);
        let end = (area.end_x + BORDER).min(roi.end_x);
        let rows = area.y.saturating_sub(BORDER).max(roi.y)..(area.end_y + BORDER).min(roi.end_y);

        // Repeating phase tables keep modulus and metadata reads out of
        // the inner loop. The halo can begin half a period before a cell.
        let mut black = [[0.; CELL]; CELL];
        let mut gain = [[0.; CELL]; CELL];
        let mut maxima = [[0f32; CELL]; CELL];
        for r in 0..CELL {
            for c in 0..CELL {
                let phase = frame.phase(start + c, roi.y + r);
                black[r][c] = frame.black[phase];
                gain[r][c] = frame.inv_range[phase];
            }
        }
        for y in rows {
            if is_cancelled(cancel) {
                return None;
            }
            let target = (y + BORDER - area.y) * PITCH + start + BORDER - area.x;
            let source = y * frame.width + start;
            let dst = &mut self.values[target..target + end - start];
            let src = &frame.samples[source..source + end - start];
            let phase = (y - roi.y) % CELL;
            let (b, g) = (black[phase], gain[phase]);
            let high = &mut maxima[phase];
            for (d, s) in dst.chunks_exact_mut(CELL).zip(src.chunks_exact(CELL)) {
                for c in 0..CELL {
                    let value = (s[c] as f32 - b[c]).max(0.) * g[c];
                    d[c] = value;
                    high[c] = high[c].max(value);
                }
            }
            let tail = src.len() % CELL;
            for c in 0..tail {
                let i = src.len() - tail + c;
                let value = (src[i] as f32 - b[c]).max(0.) * g[c];
                dst[i] = value;
                high[c] = high[c].max(value);
            }
        }
        let shift = (start - roi.x) % CELL;
        for (r, row) in maxima.into_iter().enumerate() {
            for (c, value) in row.into_iter().enumerate() {
                self.maxima[r * CELL + (c + shift) % CELL] = value;
            }
        }
        Some(())
    }
}

impl Patch {
    /// Each comparison uses two measurements of the same CFA phase.
    /// Require the other channel to be clipped at *both* endpoints.
    #[inline]
    fn witness(
        &self,
        center: usize,
        position: (usize, usize),
        roi: Region,
        stencil: &Stencil,
        level: f32,
        mut best: f32,
    ) -> f32 {
        let (x, y) = position;
        let sample = self.values[center];
        let scale = sample.max(0.25).sqrt();
        for distance in DISTANCES {
            let vertical = distance * PITCH;
            for (valid, index) in [
                (x + distance < roi.end_x - 3, center + distance),
                (y + distance < roi.end_y - 3, center + vertical),
                (x >= roi.x + distance + 3, center - distance),
                (y >= roi.y + distance + 3, center - vertical),
            ] {
                if !valid {
                    continue;
                }
                let gradient = (self.values[index] - sample) / scale;
                if gradient <= 0.034 {
                    continue;
                }
                let quality = ((gradient - 0.034) / (0.094 - 0.034)).clamp(0., 1.);
                if quality > best {
                    let clipped = ((stencil.coverage(&self.values, index) - CLIP_START) / SHOULDER)
                        .clamp(0., 1.);
                    best = best.max(quality.min(clipped));
                }
            }
            if best >= level {
                break;
            }
        }
        level.min(best)
    }

    pub(super) fn measure(
        &self,
        sensor: &GridSensor,
        cells: Region,
        x: usize,
        y: usize,
    ) -> super::analysis::Statistics {
        let first = (BORDER + (y - cells.y) * CELL) * PITCH + BORDER + (x - cells.x) * CELL;
        let index = |site: usize| first + site / CELL * PITCH + site % CELL;
        let mut sum = [0.; 3];
        let mut count = [0.; 3];
        let mut high = 0f32;
        for (site, channel) in sensor.planes.into_iter().enumerate() {
            let value = self.values[index(site)];
            sum[channel] += value;
            count[channel] += 1.;
            high = high.max(value);
        }
        if high < 0.97 {
            return super::analysis::Statistics::donor(high, sum, count);
        }
        let mut stats = super::analysis::Statistics::default();
        let (width, height) = sensor.dimensions();
        if high < CLIP_START || x == 0 || y == 0 || x + 1 >= width || y + 1 >= height {
            return stats;
        }
        for (site, channel) in sensor.planes.into_iter().enumerate() {
            let center = index(site);
            let sample = self.values[center];
            let position = (
                sensor.roi.x + x * CELL + site % CELL,
                sensor.roi.y + y * CELL + site / CELL,
            );
            for clipped in [(channel + 1) % 3, (channel + 2) % 3] {
                let stencil = &sensor.stencils[site][clipped];
                let raw = stencil.coverage(&self.values, center);
                if raw <= CLIP_START {
                    continue;
                }
                stats.observe(
                    clipped,
                    channel,
                    sample,
                    super::smoothstep(CLIP_START, 1., raw),
                );
                let level = ((raw - CLIP_START) / SHOULDER).clamp(0., 1.);
                let best = stats.support(clipped);
                if best >= level || (self.maxima[site] - sample) / sample.max(0.25).sqrt() <= 0.034
                {
                    continue;
                }
                stats.set_support(
                    clipped,
                    self.witness(center, position, sensor.roi, stencil, level, best),
                );
            }
        }
        stats.finish_cell();
        stats
    }
}
