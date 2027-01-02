//! Evaluate the same sensor tiles as the native recovery grid but keep only
//! estimates at the coarse preview's own pixel centers. Scratch is reused
//! per worker and intervening tiles that have no samples are skipped.
use super::{is_cancelled, Estimate, Grid, GridSensor, Region, Scratch, WorkingImage, NODES, SIDE};
use rayon::prelude::*;
use std::{ops::Range, sync::atomic::AtomicBool};

#[derive(Debug)]
pub(super) struct Estimates {
    width: usize,
    values: Vec<Option<Estimate>>,
}

struct Span {
    tile: usize,
    pixels: Range<usize>,
}

fn spans(len: usize, tile_at: impl Fn(usize) -> usize) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for pixel in 0..len {
        let tile = tile_at(pixel);
        if let Some(last) = spans.last_mut().filter(|last| last.tile == tile) {
            last.pixels.end += 1;
        } else {
            spans.push(Span {
                tile,
                pixels: pixel..pixel + 1,
            });
        }
    }
    spans
}

impl Estimates {
    pub(super) fn build(
        grid: &Grid,
        sensor: &GridSensor<'_>,
        head: &WorkingImage,
        (last_x, last_y): (usize, usize),
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let (left, top) = grid.first;
        let xs = spans(head.width, |x| {
            let ((i, _), _) = grid.location(x, 0);
            (i - left) / SIDE
        });
        let ys = spans(head.height, |y| {
            let ((_, j), _) = grid.location(0, y);
            (j - top) / SIDE
        });
        let mut values = vec![None; head.width * head.height];
        let mut remaining = values.as_mut_slice();
        let bands = ys
            .into_iter()
            .map(|span| {
                let (rows, rest) =
                    std::mem::take(&mut remaining).split_at_mut(span.pixels.len() * head.width);
                remaining = rest;
                (span, rows)
            })
            .collect::<Vec<_>>();
        bands
            .into_par_iter()
            .try_for_each_init(Scratch::default, |scratch, (y_span, rows)| {
                let y = top + y_span.tile * SIDE;
                for x_span in &xs {
                    let x = left + x_span.tile * SIDE;
                    let region = Region {
                        x,
                        y,
                        end_x: (x + NODES).min(last_x + 2),
                        end_y: (y + NODES).min(last_y + 2),
                    };
                    let Some(tile) = scratch.build(sensor, region, cancel)? else {
                        continue;
                    };
                    for (oy, row) in y_span.pixels.clone().zip(rows.chunks_exact_mut(head.width)) {
                        for ox in x_span.pixels.clone() {
                            let ((i, j), fraction) = grid.location(ox, oy);
                            row[ox] = tile.interpolate(i - x, j - y, fraction);
                        }
                    }
                }
                Some(())
            })?;
        (!is_cancelled(cancel)).then_some(Self {
            width: head.width,
            values,
        })
    }

    pub(super) fn get(&self, x: usize, y: usize) -> Option<Estimate> {
        self.values.get(y * self.width + x).copied().flatten()
    }
}
