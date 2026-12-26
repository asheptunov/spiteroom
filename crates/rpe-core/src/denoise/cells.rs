//! What V2 Color NR needs to know about each quarter-res cell, worked out once
//! per render. Sixteen pixels share a cell and look at up to 25 around it, so
//! doing this per pixel repeated the same work many times (#657).
use super::{
    chroma_pyramid::{
        defringe::{self, Fringe},
        straddle,
    },
    is_cancelled, AtomicBool, DenoisePlanes,
};
use rayon::prelude::*;

const NO_FRINGE: u32 = u32::MAX;

pub(super) struct Cells {
    straddle: Vec<[f32; 2]>,
    /// Position in `fringes` for each cell. Few cells sit on a strong edge.
    fringe_at: Vec<u32>,
    fringes: Vec<Fringe>,
}

impl Cells {
    /// `planes` are the chroma targets this render samples. They cover the rows
    /// being rendered; pixels also read the edge data of up to 3 rows below.
    pub(super) fn build(
        p: &DenoisePlanes,
        planes: [&[f32]; 2],
        y_bar: Option<&[f32]>,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let rows = (planes[0].len() / p.qw).min(p.qh);
        let mut cells = vec![[0.0f32; 2]; (rows + 3).min(p.qh) * p.qw];
        cells
            .par_chunks_mut(p.qw)
            .enumerate()
            .try_for_each(|(j, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (i, cell) in row.iter_mut().enumerate() {
                    *cell = straddle(p, i, j);
                }
                Some(())
            })?;
        let found: Vec<Vec<(usize, Fringe)>> = (0..rows)
            .into_par_iter()
            .map(|j| {
                if is_cancelled(cancel) {
                    return None;
                }
                let row = (0..p.qw)
                    .filter_map(|i| Some((j * p.qw + i, defringe::cell(p, planes, y_bar, i, j)?)));
                Some(row.collect())
            })
            .collect::<Option<_>>()?;
        let mut fringe_at = vec![NO_FRINGE; rows * p.qw];
        let mut fringes = Vec::with_capacity(found.iter().map(Vec::len).sum());
        for (k, fringe) in found.into_iter().flatten() {
            fringe_at[k] = fringes.len() as u32;
            fringes.push(fringe);
        }
        Some(Self {
            straddle: cells,
            fringe_at,
            fringes,
        })
    }

    #[inline]
    pub(super) fn straddle(&self, k: usize) -> Option<[f32; 2]> {
        self.straddle.get(k).copied()
    }

    #[inline]
    pub(super) fn fringe(&self, k: usize) -> Option<&Fringe> {
        self.fringes.get(*self.fringe_at.get(k)? as usize)
    }
}

/// [`straddle`] of cell `(i, j)`, from `cells` when they cover it.
#[inline]
pub(super) fn straddle_at(
    cells: Option<&Cells>,
    p: &DenoisePlanes,
    i: usize,
    j: usize,
) -> [f32; 2] {
    cells
        .and_then(|c| c.straddle(j * p.qw + i))
        .unwrap_or_else(|| straddle(p, i, j))
}

#[cfg(test)]
#[path = "cells_tests.rs"]
mod tests;
