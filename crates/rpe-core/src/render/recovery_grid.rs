//! Recover clipped channels from the colors of nearby, less exposed samples.
//! The grid is anchored to the full sensor ROI, even for a crop or preview.
//! Only tiles needed by the working image survive the build.

use super::{is_cancelled, roi, smoothstep, AtomicBool, DecodedRaw, Frame, WorkingImage};
use rayon::prelude::*;

mod analysis;
mod model;
mod preview;
mod sensor;
mod tile;

#[cfg(test)]
mod tests;

use analysis::Scratch;
use model::{Estimate, Neutral};
use sensor::GridSensor;
use tile::Tile;

type Rgb = [f32; 3];

/// Both Bayer and X-Trans repeat over six pixels. Align cells to the ROI,
/// never to the tile or to the possibly fractional preview origin.
const CELL: usize = 6;
const SIDE: usize = 64;
const NODES: usize = SIDE + 1; // The last interpolation interval needs both ends.
const SHOULDER: f32 = 0.016;
const CLIP_START: f32 = 1. - SHOULDER;

#[derive(Clone, Copy)]
struct Region {
    x: usize,
    y: usize,
    end_x: usize,
    end_y: usize,
}

impl Region {
    fn width(self) -> usize {
        self.end_x - self.x
    }

    fn height(self) -> usize {
        self.end_y - self.y
    }
}

#[derive(Default)]
struct Bounds(Option<Region>);

impl Bounds {
    fn include(&mut self, x: usize, y: usize) {
        let bounds = self.0.get_or_insert(Region {
            x,
            y,
            end_x: x + 1,
            end_y: y + 1,
        });
        bounds.x = bounds.x.min(x);
        bounds.y = bounds.y.min(y);
        bounds.end_x = bounds.end_x.max(x + 1);
        bounds.end_y = bounds.end_y.max(y + 1);
    }

    /// Support requires witnesses on all four sides. Outside their bounds
    /// lift is zero, but one extra node can still supply interpolated color.
    fn footprint(self, tile: Region) -> Option<Region> {
        let bounds = self.0?;
        if bounds.end_x <= tile.x
            || bounds.end_y <= tile.y
            || bounds.x >= tile.end_x
            || bounds.y >= tile.end_y
        {
            return None;
        }
        Some(Region {
            x: tile.x.max(bounds.x.saturating_sub(1)),
            y: tile.y.max(bounds.y.saturating_sub(1)),
            end_x: tile.end_x.min(bounds.end_x + 1),
            end_y: tile.end_y.min(bounds.end_y + 1),
        })
    }
}

#[derive(Debug)]
pub(super) struct Grid {
    dimensions: (usize, usize),
    origin: (f32, f32),
    step: usize,
    first: (usize, usize),
    columns: usize,
    tiles: Vec<Option<Box<Tile>>>,
    preview: Option<preview::Estimates>,
    neutral: Neutral,
}

impl Grid {
    /// A cancelled worker discards the whole plan. Even an empty plan has
    /// the sensor precision and white balance needed at fully blown pixels.
    pub(super) fn build(
        head: &WorkingImage,
        raw: &DecodedRaw,
        wb: Rgb,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        if is_cancelled(cancel) {
            return None;
        }
        let frame = Frame::new(raw);
        let (left, top, width, height) = roi(raw);
        let dimensions = (width / CELL, height / CELL);
        let quantum = frame.inv_range.iter().copied().fold(0., f32::max);
        let mut grid = Self {
            dimensions,
            origin: head.origin,
            step: head.downsample,
            first: (0, 0),
            columns: 0,
            tiles: Vec::new(),
            preview: None,
            neutral: Neutral::new(wb, quantum),
        };
        if dimensions.0 < 2
            || dimensions.1 < 2
            || head.width == 0
            || head.height == 0
            || !matches!((frame.cfa_w, frame.cfa_h), (2, 2) | (6, 6))
            || !(0..3).all(|c| frame.cfa_plane.contains(&c))
        {
            return Some(grid);
        }
        let sensor = GridSensor::new(
            &frame,
            Region {
                x: left,
                y: top,
                end_x: left + width,
                end_y: top + height,
            },
            wb,
            quantum,
        );
        let ((x, y), _) = grid.location(0, 0);
        let ((last_x, last_y), _) = grid.location(head.width - 1, head.height - 1);
        let columns = (last_x - x + 1).div_ceil(SIDE);
        let rows = (last_y - y + 1).div_ceil(SIDE);
        grid.first = (x, y);
        grid.columns = columns;
        // At coarse preview scales many grid nodes are never sampled. If
        // retaining the sensor grid could exceed the working image budget,
        // retain just the interpolated output estimates instead.
        let nodes = columns.saturating_mul(rows).saturating_mul(NODES * NODES);
        if head.downsample > 1 && nodes > head.width.saturating_mul(head.height).saturating_mul(2) {
            grid.preview = Some(preview::Estimates::build(
                &grid,
                &sensor,
                head,
                (last_x, last_y),
                cancel,
            )?);
            return Some(grid);
        }
        grid.tiles.resize_with(columns * rows, || None);

        // Spread clustered highlights across workers. Each owns one mosaic
        // and moment buffer (<3 MiB), even when every tile needs analysis.
        let count = grid.tiles.len().min(rayon::current_num_threads()).min(4);
        let mut workers: Vec<_> = (0..count)
            .map(|_| Vec::with_capacity(grid.tiles.len().div_ceil(count)))
            .collect();
        for (index, entry) in grid.tiles.iter_mut().enumerate() {
            workers[index % count].push((index, entry));
        }
        workers.into_par_iter().try_for_each(|entries| {
            let mut scratch = Scratch::default();
            for (index, entry) in entries {
                let x = x + index % columns * SIDE;
                let y = y + index / columns * SIDE;
                let region = Region {
                    x,
                    y,
                    end_x: (x + NODES).min(last_x + 2),
                    end_y: (y + NODES).min(last_y + 2),
                };
                *entry = scratch.build(&sensor, region, cancel)?;
            }
            Some(())
        })?;
        if grid.tiles.iter().all(Option::is_none) {
            grid.tiles = Vec::new();
        }
        (!is_cancelled(cancel)).then_some(grid)
    }

    #[inline]
    fn location(&self, x: usize, y: usize) -> ((usize, usize), (f32, f32)) {
        let axis = |pixel: usize, origin: f32, len: usize| {
            let center = (pixel as f32 + origin + 0.5) * self.step as f32;
            let pos = (center / CELL as f32 - 0.5).clamp(0., (len - 1) as f32);
            let index = (pos as usize).min(len - 2);
            (index, pos - index as f32)
        };
        let (i, u) = axis(x, self.origin.0, self.dimensions.0);
        let (j, v) = axis(y, self.origin.1, self.dimensions.1);
        ((i, j), (u, v))
    }

    #[inline]
    fn estimate(&self, x: usize, y: usize) -> Option<Estimate> {
        if let Some(preview) = &self.preview {
            return preview.get(x, y);
        }
        if self.tiles.is_empty() {
            return None;
        }
        let ((i, j), fraction) = self.location(x, y);
        let dx = i.checked_sub(self.first.0)?;
        let dy = j.checked_sub(self.first.1)?;
        if dx / SIDE >= self.columns {
            return None;
        }
        let tile = self
            .tiles
            .get(dy / SIDE * self.columns + dx / SIDE)?
            .as_ref()?;
        tile.interpolate(dx % SIDE, dy % SIDE, fraction)
    }

    #[inline]
    pub(super) fn recover(&self, x: usize, y: usize, camera: Rgb, plateau: Option<Rgb>) -> Rgb {
        let base = self.neutral.recover(camera, plateau);
        match self.estimate(x, y) {
            Some(estimate) => estimate.recover(camera, base),
            None => base,
        }
    }
}
