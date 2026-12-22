//! Recover clipped channels from the colors of nearby, less exposed samples.
//! The grid is anchored to the full sensor ROI, even for a crop or preview.
//! Only tiles needed by the working image survive the build.

use super::{is_cancelled, roi, smoothstep, AtomicBool, DecodedRaw, Frame, WorkingImage};
use rayon::prelude::*;

mod analysis;
mod model;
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

#[derive(Debug)]
pub(super) struct Grid {
    dimensions: (usize, usize),
    origin: (f32, f32),
    step: usize,
    first: (usize, usize),
    columns: usize,
    tiles: Vec<Option<Box<Tile>>>,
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
        grid.tiles.resize_with(columns * rows, || None);

        // Bound the temporary normalized mosaic and moment buffers to two
        // workers, independently of the render thread pool size.
        let chunk = grid.tiles.len().div_ceil(2);
        grid.tiles
            .par_chunks_mut(chunk)
            .enumerate()
            .try_for_each(|(lane, entries)| {
                let mut scratch = Scratch::default();
                for (local, entry) in entries.iter_mut().enumerate() {
                    let index = lane * chunk + local;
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
