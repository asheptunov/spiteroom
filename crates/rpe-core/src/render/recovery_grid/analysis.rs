//! Summarize unclipped color and test for consistent, varying measurements
//! underneath a clipped channel. All windows have finite support, so a tile
//! cut through a highlight sees the same samples as the full image.

use super::sensor::{GridSensor, Patch};
use super::tile::Tile;
use super::{is_cancelled, smoothstep, AtomicBool, Estimate, Region, Rgb, NODES};

const RADIUS: usize = 13;
const DIAMETER: usize = 2 * RADIUS + 1;
pub(super) const MAX_CELLS: usize = NODES + 2 * RADIUS;

#[derive(Clone, Copy, Default)]
struct Moment {
    weight: f32,
    sum: f32,
    squares: f32,
}

impl Moment {
    fn mean_and_variance(self) -> (f32, f32) {
        let weight = self.weight.max(1e-12);
        let mean = self.sum / weight;
        (mean, (self.squares / weight - mean * mean).max(0.))
    }
}

#[derive(Clone, Copy, Default)]
struct Evidence {
    // The two other channels, in cyclic RGB order after the clipped one.
    survivors: [Moment; 2],
    // Left, right, above and below. Require support on all four sides.
    sides: [f32; 4],
}

impl Evidence {
    fn strength(self, color: Rgb, channel: usize) -> (f32, f32) {
        let mut variation = 0f32;
        let measured = self.survivors.map(|moment| {
            let (mean, variance) = moment.mean_and_variance();
            // Compare variation relative to signal, limiting the influence
            // of dark, noisy measurements.
            variation = variation.max(smoothstep(
                0.013 * 0.013,
                0.022 * 0.022,
                variance / mean.max(0.16),
            ));
            (mean, variance.sqrt())
        });
        let mut compatible = 1f32;
        for i in 0..2 {
            let a = (channel + 1 + i) % 3;
            let b = (channel + 2 - i) % 3;
            let expected = color[b] / color[a].max(0.01);
            let (mean, spread) = measured[i];
            let (other, other_spread) = measured[1 - i];
            // Transform each surviving channel into the other. A second
            // clipped channel can itself lose contrast, so relax the test
            // where its distribution reaches white.
            let error = (mean * expected).min(1.) - other;
            let slope = spread * expected - other_spread;
            let clipped = smoothstep(0.84, 0.98, other + other_spread);
            let disagreement = smoothstep(0.045, 0.09, error).max(smoothstep(0.045, 0.09, slope));
            compatible = compatible.min(1. - (1. - clipped) * disagreement);
        }
        (variation, compatible)
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Statistics {
    weight: f32,
    color: Rgb,
    squares: Rgb,
    clips: [Evidence; 3],
}

impl Statistics {
    pub(super) fn donor(high: f32, sum: Rgb, count: Rgb) -> Self {
        let weight = (1. - smoothstep(0.88, 0.97, high)) * smoothstep(0.34, 0.7, high);
        // Exposure differences along a real ramp are not hue disagreement.
        let exposure = (0..3).map(|i| sum[i] / count[i]).fold(1e-5f32, f32::max);
        let gain = 0.75 / exposure;
        let color: Rgb = std::array::from_fn(|i| gain * sum[i] / count[i]);
        Self {
            weight,
            color: color.map(|v| weight * v),
            squares: color.map(|v| weight * v * v),
            ..Self::default()
        }
    }

    pub(super) fn observe(&mut self, clipped: usize, survivor: usize, value: f32, weight: f32) {
        let i = (survivor + 3 - clipped) % 3 - 1;
        let moment = &mut self.clips[clipped].survivors[i];
        moment.weight += weight;
        moment.sum += weight * value;
    }

    pub(super) fn finish_cell(&mut self) {
        // Record the weighted square of each *cell mean*. This discards
        // within-cell noise that can otherwise look like a real gradient.
        for clip in &mut self.clips {
            for moment in &mut clip.survivors {
                if moment.weight > 0. {
                    moment.squares = moment.sum * moment.sum / moment.weight;
                }
            }
        }
    }

    pub(super) fn support(&self, c: usize) -> f32 {
        self.clips[c].sides[0]
    }

    pub(super) fn set_support(&mut self, c: usize, value: f32) {
        self.clips[c].sides = [value; 4];
    }

    fn usable(&self) -> bool {
        self.clips.iter().any(|e| e.sides[0] > 0.)
    }

    fn accumulate(&mut self, source: &Self, kernel: &Kernel, vertical: bool) {
        let w = kernel.weight;
        if source.weight != 0. {
            self.weight += w * source.weight;
            for c in 0..3 {
                self.color[c] += w * source.color[c];
                self.squares[c] += w * source.squares[c];
            }
        }
        for (out, src) in self.clips.iter_mut().zip(&source.clips) {
            if src.survivors.iter().all(|m| m.weight == 0.) {
                continue;
            }
            for (dst, m) in out.survivors.iter_mut().zip(&src.survivors) {
                dst.weight += w * m.weight;
                dst.sum += w * m.sum;
                dst.squares += w * m.squares;
            }
            for (i, (dst, side)) in out.sides.iter_mut().zip(src.sides).enumerate() {
                let mut support = side.min(kernel.cutoff);
                if (i >= 2) == vertical {
                    support = support.min(kernel.direction[i % 2]);
                }
                *dst = dst.max(support);
            }
        }
    }

    fn estimate(self, bound: f32) -> Estimate {
        let n = self.weight.max(1e-4);
        let color = self.color.map(|sum| sum / n);
        let strength = smoothstep(1.5, 8., n);
        let variance = self
            .squares
            .into_iter()
            .zip(color)
            .map(|(sum, mean)| (sum / n - mean * mean).max(0.) / (mean * mean + 0.003))
            .fold(0., f32::max);
        let coherence = 1. - smoothstep(0.10 * 0.10, 0.24 * 0.24, variance);
        let lift = std::array::from_fn(|c| {
            let evidence = self.clips[c];
            let support = evidence.sides.into_iter().fold(1., f32::min);
            if support == 0. {
                return 0.;
            }
            let (variation, compatible) = evidence.strength(color, c);
            bound * support * variation * coherence * strength * compatible
        });
        Estimate { color, lift }
    }
}

struct Kernel {
    weight: f32,
    cutoff: f32,
    direction: [f32; 2],
}

impl Kernel {
    fn new(index: usize) -> Self {
        let d = index as f32 - RADIUS as f32;
        let width = (RADIUS + 1) as f32;
        Self {
            weight: 1. - smoothstep(0., width, d.abs()),
            cutoff: 1. - smoothstep(7., width, d.abs()),
            direction: [smoothstep(-0.8, 0.8, -d), smoothstep(-0.8, 0.8, d)],
        }
    }
}

#[derive(Default)]
pub(super) struct Scratch {
    patch: Patch,
    cells: Vec<Statistics>,
    row: Vec<Statistics>,
}

impl Scratch {
    pub(super) fn build(
        &mut self,
        sensor: &GridSensor,
        tile: Region,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Box<Tile>>> {
        if is_cancelled(cancel) {
            return None;
        }
        let (width, height) = sensor.dimensions();
        let window = Region {
            x: tile.x.saturating_sub(RADIUS),
            y: tile.y.saturating_sub(RADIUS),
            end_x: (tile.end_x + RADIUS).min(width),
            end_y: (tile.end_y + RADIUS).min(height),
        };
        if !self.patch.prepare(sensor, window, cancel)? {
            return Some(None);
        }
        if self.cells.is_empty() {
            self.cells.reserve_exact(MAX_CELLS * MAX_CELLS);
            self.row.resize(NODES, Statistics::default());
        }
        self.cells
            .resize(window.width() * window.height(), Statistics::default());
        let mut bounds = Region {
            x: tile.end_x,
            y: tile.end_y,
            end_x: 0,
            end_y: 0,
        };
        for (y, row) in self.cells.chunks_exact_mut(window.width()).enumerate() {
            if is_cancelled(cancel) {
                return None;
            }
            let y = window.y + y;
            for (x, stats) in row.iter_mut().enumerate() {
                let x = window.x + x;
                *stats = self.patch.measure(sensor, window, x, y);
                if stats.usable() {
                    bounds.x = bounds.x.min(x);
                    bounds.y = bounds.y.min(y);
                    bounds.end_x = bounds.end_x.max(x + 1);
                    bounds.end_y = bounds.end_y.max(y + 1);
                }
            }
        }
        if bounds.end_x <= tile.x
            || bounds.end_y <= tile.y
            || bounds.x >= tile.end_x
            || bounds.y >= tile.end_y
        {
            return Some(None);
        }
        // A point outside these bounds lacks a witness on at least one
        // side. Include one extra node for the interpolation footprint.
        let active = Region {
            x: tile.x.max(bounds.x.saturating_sub(1)),
            y: tile.y.max(bounds.y.saturating_sub(1)),
            end_x: tile.end_x.min(bounds.end_x + 1),
            end_y: tile.end_y.min(bounds.end_y + 1),
        };
        let kernel = std::array::from_fn(Kernel::new);
        self.horizontal(window, active, &kernel, cancel)?;
        let mut grid = vec![Estimate::default(); NODES * NODES];
        for y in active.y..active.end_y {
            if is_cancelled(cancel) {
                return None;
            }
            for x in active.x..active.end_x {
                let mut stats = Statistics::default();
                for source in y.saturating_sub(RADIUS)..(y + RADIUS + 1).min(window.end_y) {
                    let index = (source - window.y) * window.width() + x - active.x;
                    stats.accumulate(&self.cells[index], &kernel[source + RADIUS - y], true);
                }
                grid[(y - tile.y) * NODES + x - tile.x] = stats.estimate(sensor.bound);
            }
        }
        Some(Tile::pack(&grid))
    }

    /// Each completed row is at most one tile wide. Pack the columns
    /// against the left edge of its source row for the vertical pass.
    fn horizontal(
        &mut self,
        window: Region,
        active: Region,
        kernel: &[Kernel; DIAMETER],
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        for y in active.y.saturating_sub(RADIUS)..(active.end_y + RADIUS).min(window.end_y) {
            if is_cancelled(cancel) {
                return None;
            }
            let start = (y - window.y) * window.width();
            let row = &mut self.cells[start..start + window.width()];
            for x in active.x..active.end_x {
                let mut stats = Statistics::default();
                for source in x.saturating_sub(RADIUS)..(x + RADIUS + 1).min(window.end_x) {
                    stats.accumulate(&row[source - window.x], &kernel[source + RADIUS - x], false);
                }
                self.row[x - active.x] = stats;
            }
            row[..active.width()].copy_from_slice(&self.row[..active.width()]);
        }
        Some(())
    }
}
