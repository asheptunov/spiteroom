//! The average color of the area around each cell.
//!
//! Noise and false color change from cell to cell, so an average cancels them
//! out. What is left is the color of the subject. Without comparing it, a small
//! or blurred object loses its color to a background that is as bright.
use super::{is_cancelled, AtomicBool, Pass, Row, COLOR_FALLOFF, EDGE};
use rayon::prelude::*;

/// How much the color of areas may differ at the first level, relative to the
/// brightness noise of a pixel.
const TOLERANCE: f32 = 6.;
/// Brightness noise at which twice that is accepted, that of recent full-frame
/// cameras at ISO 16000 to 20000. Up to ISO 5000 the limit hardly changes. Above,
/// noise hides most small colored areas anyway, and a strict limit would break
/// soft transitions between strong colors into patches.
const HIGH_NOISE: f32 = 0.0217;
/// Edges and thin lines have colored fringes, which are part of the average.
/// Accept this share of the step in brightness.
const FRINGE: f32 = 0.3;
/// Wide false color is left in the average too. Accept this share of the variance
/// that fine patterns can cause.
const PATTERN: f32 = 0.1;
/// Average over the distances below this level.
const LEVELS: i32 = 1;

/// Distances in cells, if `first` is their finest level.
pub(super) fn steps(first: i32) -> impl Iterator<Item = usize> {
    (first..LEVELS).map(move |level| 1 << (level - first))
}

/// How much the color of areas may differ at the first level.
pub(super) fn limit(noise: f32) -> f32 {
    let high = (noise / HIGH_NOISE) * (noise / HIGH_NOISE);
    TOLERANCE * noise * (1. + high * high * high)
}

/// Half the inverse of a cell's squared tolerance. `mixed` is the result of
/// [`between`](super::between), relative to an edge. `pattern` is the variance of
/// false color.
#[inline]
pub(super) fn tolerance(limit: f32, level: i32, mixed: f32, pattern: f32) -> f32 {
    let color = limit * COLOR_FALLOFF.powi(level);
    0.5 / (color.powi(2) + (FRINGE * EDGE * mixed).powi(2) + PATTERN * pattern)
}

impl Pass<'_> {
    /// Average the colors of cells of similar brightness, whatever their color.
    pub(super) fn average_areas(
        &self,
        first: i32,
        cancel: Option<&AtomicBool>,
    ) -> Option<Vec<[f32; 2]>> {
        let width = self.size.0;
        let mut areas = self.color.to_vec();
        let mut next = areas.clone();
        for step in steps(first) {
            let pass = Pass {
                color: &areas,
                areas: &areas,
                step,
                ..*self
            };
            next.par_chunks_mut(width).enumerate().try_for_each_init(
                || Row::new(width),
                |row, (j, out)| {
                    if is_cancelled(cancel) {
                        return None;
                    }
                    pass.run(j, 1., row, out);
                    Some(())
                },
            )?;
            std::mem::swap(&mut areas, &mut next);
        }
        Some(areas)
    }
}
