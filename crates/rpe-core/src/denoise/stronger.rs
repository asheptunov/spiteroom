//! A native guide can move between viewports. Keep one exact guided
//! pair with the guide, independent of the reconstruction and later edits.
use super::{
    chroma::Tuning,
    color_levels::{self, Reach},
    is_cancelled, AtomicBool, DenoiseApply, DenoisePlanes,
};
use std::sync::{Arc, Mutex};

const LIMIT: usize = 32 * 1024 * 1024;
/// The three planes of `color_levels` need ~37.5 MiB on 50 MP sensors. Keep
/// them cached (#675).
const LEVELS_LIMIT: usize = 48 * 1024 * 1024;
/// A pan can reuse up to another 512 sensor rows before extending Levels.
const LEVELS_LOOKAHEAD: usize = 128;

#[derive(Debug, PartialEq)]
pub(crate) struct Targets {
    pub(super) chroma: [Vec<f32>; 2],
    /// Only with colors from `color_levels`: how far each block lies between
    /// its neighbors in brightness.
    pub(super) mixed: Option<Vec<f32>>,
}

impl Targets {
    pub(super) fn pair(chroma: [Vec<f32>; 2]) -> Self {
        Self {
            chroma,
            mixed: None,
        }
    }

    pub(super) fn levels(chroma: [Vec<f32>; 2], mixed: Vec<f32>) -> Self {
        Self {
            chroma,
            mixed: Some(mixed),
        }
    }

    fn capacity_sum(&self) -> usize {
        self.chroma[0]
            .capacity()
            .saturating_add(self.chroma[1].capacity())
            .saturating_add(self.mixed.as_ref().map_or(0, Vec::capacity))
    }
}

pub(super) type Pair = Arc<Targets>;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Key {
    Guided {
        radius: f32,
        epsilon_bits: u32,
        spread_gain: f32,
    },
    Levels(Reach),
    /// The color pyramid of V2.0.
    Pyramid {
        radius: f32,
        sensitivity: f32,
        detail_scale: f32,
    },
}

impl Key {
    fn new(radius: f32, epsilon: f32, spread_gain: f32) -> Self {
        Self::Guided {
            radius,
            epsilon_bits: epsilon.to_bits(),
            spread_gain,
        }
    }
}

struct Entry {
    key: Key,
    pair: Pair,
}

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<Entry>>);

// A memoized derivative never participates in pixel identity or moves
// into a deep clone of the native guide.
impl Clone for Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

fn fits_limit(planes: &[usize], limit: usize) -> bool {
    planes
        .iter()
        .try_fold(0usize, |acc, &n| acc.checked_add(n))
        .is_some_and(|n| n <= limit / size_of::<f32>())
}

fn fits(a: usize, b: usize) -> bool {
    fits_limit(&[a, b], LIMIT)
}

impl Cache {
    pub(super) fn get_or_build(
        &self,
        key: Key,
        retain: bool,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce() -> Option<Targets>,
    ) -> Option<Pair> {
        self.get_or_build_covering(key, retain, 0, cancel, |_| build())
    }

    fn get_or_build_covering(
        &self,
        key: Key,
        retain: bool,
        min_cells: usize,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce(bool) -> Option<Targets>,
    ) -> Option<Pair> {
        let hit = |slot: &Option<Entry>| {
            slot.as_ref()
                .filter(|e| e.key == key && e.pair.chroma[0].len() >= min_cells)
                .map(|e| Arc::clone(&e.pair))
        };
        let extends_prefix = {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            if let Some(pair) = hit(&slot) {
                return Some(pair);
            }
            // A short Levels prefix won't serve the next window. Release
            // it before allocating the larger target and its scratch.
            let extends_prefix =
                retain && min_cells > 0 && slot.as_ref().is_some_and(|e| e.key == key);
            if extends_prefix {
                *slot = None;
            }
            extends_prefix
        };
        // Filtering uses Rayon. Never hold the lock during computation.
        let pair = Arc::new(build(extends_prefix)?);
        if is_cancelled(cancel) {
            return None;
        }
        let limit = match key {
            Key::Guided { .. } | Key::Pyramid { .. } => LIMIT,
            Key::Levels(_) => LEVELS_LIMIT,
        };
        let caps = [
            pair.chroma[0].capacity(),
            pair.chroma[1].capacity(),
            pair.mixed.as_ref().map_or(0, Vec::capacity),
        ];
        if retain && fits_limit(&caps, limit) {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            // Another thread may have finished the same work. Share it.
            if let Some(existing) = hit(&slot) {
                if min_cells == 0 || existing.chroma[0].len() >= pair.chroma[0].len() {
                    return Some(existing);
                }
            }
            *slot = Some(Entry {
                key,
                pair: Arc::clone(&pair),
            });
        }
        Some(pair)
    }
}

/// A viewport's requested coverage. Legacy caches retain full targets;
/// a progressive Levels cache can retain a checked prefix across pans.
#[derive(Clone, Copy)]
pub(crate) struct Scope {
    pub(super) retain: bool,
    pub(super) rows: usize,
}

impl DenoisePlanes {
    pub(crate) fn scope(&self, retain: bool, bottom: usize) -> Scope {
        // The padded working head is relative to the active image. Its last
        // pixel can touch the next guide row in either interpolation grid.
        let rows = bottom.div_ceil(super::SCALE).saturating_add(1).min(self.qh);
        Scope { retain, rows }
    }

    pub(super) fn full(&self, retain: bool) -> Scope {
        Scope {
            retain,
            rows: self.qh,
        }
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        let values = [
            &self.y,
            &self.raw_cr,
            &self.raw_cb,
            &self.default_cr,
            &self.default_cb,
            &self.nyquist,
        ]
        .into_iter()
        .map(Vec::capacity)
        .sum::<usize>();
        let slot = self.stronger.0.lock().unwrap_or_else(|e| e.into_inner());
        let extra = slot.as_ref().map_or(0, |e| e.pair.capacity_sum());
        (values + extra) * size_of::<f32>()
    }

    #[cfg(test)]
    pub(crate) fn retained_color(&self) -> std::sync::Weak<Targets> {
        let slot = self.stronger.0.lock().unwrap_or_else(|e| e.into_inner());
        Arc::downgrade(&slot.as_ref().unwrap().pair)
    }

    /// Rows to build, and whether a pair for the whole guide may be kept.
    pub(super) fn retention(&self, scope: Scope) -> (usize, bool) {
        let retain = scope.retain && fits(self.y.len(), self.y.len());
        (if retain { self.qh } else { scope.rows }, retain)
    }

    pub(super) fn stronger_target(
        &self,
        radius: f32,
        epsilon: f32,
        scope: Scope,
        spread_gain: f32,
        cancel: Option<&AtomicBool>,
    ) -> Option<Pair> {
        let key = Key::new(radius, epsilon, spread_gain);
        let (rows, retain) = self.retention(scope);
        self.stronger.get_or_build(key, retain, cancel, || {
            self.guided_color(radius, epsilon, spread_gain, rows, cancel)
                .map(Targets::pair)
        })
    }

    /// Color from `color_levels`.
    pub(super) fn levels(
        &self,
        reach: Reach,
        scope: Scope,
        cancel: Option<&AtomicBool>,
    ) -> Option<Pair> {
        let whole_fits = fits_limit(&[self.y.len(); 3], LEVELS_LIMIT);
        if self.progressive_levels && whole_fits {
            let min_cells = color_levels::target_rows(scope.rows, self.qh) * self.qw;
            let rows = if scope.retain {
                scope.rows.saturating_add(LEVELS_LOOKAHEAD).min(self.qh)
            } else {
                scope.rows
            };
            return self.stronger.get_or_build_covering(
                Key::Levels(reach),
                scope.retain,
                min_cells,
                cancel,
                |extends_prefix| {
                    // A retained prefix improves the first tile. Fill the
                    // cache once on a miss when the whole target fits, so
                    // consecutive pans don't repeat progressively larger work.
                    let rows = if extends_prefix { self.qh } else { rows };
                    color_levels::filter_banded(self, reach, rows, cancel)
                },
            );
        }
        let retain = scope.retain && whole_fits;
        self.stronger
            .get_or_build(Key::Levels(reach), retain, cancel, || {
                let rows = if retain { self.qh } else { scope.rows };
                if self.progressive_levels {
                    color_levels::filter_banded(self, reach, rows, cancel)
                } else {
                    color_levels::filter(self, reach, rows, cancel)
                }
            })
    }
}

impl DenoiseApply<'_> {
    #[inline]
    pub(super) fn color_planes(&self) -> [&[f32]; 2] {
        match self.stronger.as_deref() {
            Some(t) => [&t.chroma[0], &t.chroma[1]],
            None => [&self.planes.default_cr, &self.planes.default_cb],
        }
    }

    /// Present when the color comes from `color_levels`.
    #[inline]
    pub(super) fn mixed_plane(&self) -> Option<&[f32]> {
        self.stronger.as_deref().and_then(|t| t.mixed.as_deref())
    }
}

impl Tuning {
    /// Settings of the `color_levels` filter, unless this is an older edit.
    pub fn reach(&self, amount: f32) -> Option<Reach> {
        let reach = Reach::new(amount, self.detail, self.smoothness, self.areas);
        self.filter.levels.then_some(reach)
    }
}

impl DenoiseApply<'_> {
    /// Take the color from `color_levels`.
    pub(super) fn use_levels(
        &mut self,
        tuning: &Tuning,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        let reach =
            |smoothness| Reach::new(self.color_amount, tuning.detail, smoothness, tuning.areas);
        let scope = |retain| Scope {
            retain,
            rows: self.target_rows,
        };
        // Masks always use neutral Smoothness. Keep that filter ready for them.
        let shared = if self.retain_stronger || tuning.smoothness == 0. {
            Some(
                self.planes
                    .levels(reach(0.), scope(self.retain_stronger), cancel)?,
            )
        } else {
            None
        };
        self.stronger = if tuning.smoothness == 0. {
            shared
        } else {
            Some(
                self.planes
                    .levels(reach(tuning.smoothness), scope(false), cancel)?,
            )
        };
        Some(())
    }
}

#[cfg(test)]
#[path = "stronger_tests.rs"]
mod tests;
