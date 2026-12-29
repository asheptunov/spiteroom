//! The average color of the area around each cell.
//!
//! Noise and false color change from cell to cell, so an average cancels them
//! out. What is left is the color of the subject. Without comparing it, a small
//! or blurred object loses its color to a background that is as bright.
use super::{is_cancelled, AtomicBool, Pass, Row, COLOR_FALLOFF, EDGE};
use crate::develop::{DevelopSettings, V2Minor};
use rayon::prelude::*;

/// How much the color of areas may differ. A saved edit keeps that of its version.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Limit {
    /// The background still colored the outline of a subject as bright as itself.
    V2_1,
    Strict,
}

/// The strict limit, on square roots. It does not shrink with the noise, or false
/// color along edges would stay. Only the cleanest photos have a lower one.
const STRICT: f32 = 0.019;
/// Brightness noise at which twice that is accepted, that of recent full-frame
/// cameras at ISO 8000 to 10000. Up to ISO 5000 the limit hardly changes. At ISO
/// 20000 noise hides most small colored areas anyway, and a strict limit would
/// break soft transitions between strong colors into patches.
const HIGH_NOISE: f32 = 0.0172;
/// How much areas may differ when averaging them again, relative to the limit.
/// Higher values take color from small areas in clean photos.
const AGAIN: f32 = 0.7;
/// Edges and thin lines have colored fringes, which are part of the average.
/// Accept this share of the step in brightness.
const FRINGE: f32 = 0.3;
/// Wide false color is left in the average too. Accept this share of the variance
/// that fine patterns can cause.
const PATTERN: f32 = 0.1;
/// Average over the distances below this level.
const LEVELS: i32 = 1;

impl Limit {
    pub fn new(settings: &DevelopSettings) -> Self {
        match settings.v2_minor {
            V2Minor::V2_0 | V2Minor::V2_1 => Self::V2_1,
            V2Minor::V2_2 => Self::Strict,
        }
    }

    /// How much the color of areas may differ at the first level, given the
    /// brightness noise of a pixel.
    pub(super) fn at(self, noise: f32) -> f32 {
        let clean = 6. * noise;
        match self {
            Self::V2_1 => {
                let high = (noise / 0.0217) * (noise / 0.0217);
                clean * (1. + high * high * high)
            }
            Self::Strict => clean.min(STRICT) * (1. + (noise / HIGH_NOISE).powi(10)),
        }
    }

    /// Levels to average over, with `first` as the finest. The strict limit is
    /// close to the noise of a single average. Repeat it for a steadier one, only
    /// across areas that are already similar.
    fn passes(self, first: i32) -> impl Iterator<Item = (i32, bool)> {
        let again = match self {
            Self::V2_1 => 0..0,
            Self::Strict => 0..LEVELS + 1,
        };
        let again = again.filter(move |&level| level >= first);
        let once = (first..LEVELS).map(|level| (level, false));
        once.chain(again.map(|level| (level, true)))
    }

    /// Distances in cells, if `first` is their finest level.
    pub(super) fn steps(self, first: i32) -> impl Iterator<Item = usize> {
        self.passes(first)
            .map(move |(level, _)| 1 << (level - first))
    }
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
    /// Average the colors of cells of similar brightness, at first whatever their
    /// color.
    pub(super) fn average_areas(
        &self,
        first: i32,
        (limit, noise): (Limit, f32),
        cancel: Option<&AtomicBool>,
    ) -> Option<Vec<[f32; 2]>> {
        let width = self.size.0;
        let mut areas = self.color.to_vec();
        let mut next = areas.clone();
        for (level, again) in limit.passes(first) {
            let by_area = if again {
                tolerance(AGAIN * limit.at(noise), level, 0., 0.)
            } else {
                0.
            };
            let pass = Pass {
                color: &areas,
                areas: &areas,
                step: 1 << (level - first),
                ..*self
            };
            next.par_chunks_mut(width).enumerate().try_for_each_init(
                || Row::new(width),
                |row, (j, out)| {
                    if is_cancelled(cancel) {
                        return None;
                    }
                    row.limits.fill([0., by_area]);
                    pass.run(j, 1., row, out);
                    Some(())
                },
            )?;
            std::mem::swap(&mut areas, &mut next);
        }
        Some(areas)
    }
}
