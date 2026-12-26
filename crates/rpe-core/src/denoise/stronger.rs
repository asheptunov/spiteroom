//! A native guide can move between viewports. Keep one exact guided
//! pair with the guide, independent of the reconstruction and later edits.
use super::{is_cancelled, AtomicBool, DenoiseApply, DenoisePlanes};
use std::sync::{Arc, Mutex};

const LIMIT: usize = 32 * 1024 * 1024;
/// Three-plane chroma pyramid (`cr`, `cb`, `y_bar`) needs ~37.5 MiB on 50 MP
/// sensors; keep a dedicated ceiling so high-MP full-res heads stay cached (#675).
const PYRAMID_LIMIT: usize = 48 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) struct Targets {
    pub(super) chroma: [Vec<f32>; 2],
    /// Diffused quarter-res luminance co-filtered alongside `(cr, cb)` in the
    /// V2 chroma pyramid (`None` for legacy guided filters).
    pub(super) y_bar: Option<Vec<f32>>,
}

impl Targets {
    pub(super) fn pair(chroma: [Vec<f32>; 2]) -> Self {
        Self {
            chroma,
            y_bar: None,
        }
    }

    pub(super) fn with_y_bar(chroma: [Vec<f32>; 2], y_bar: Vec<f32>) -> Self {
        Self {
            chroma,
            y_bar: Some(y_bar),
        }
    }

    fn capacity_sum(&self) -> usize {
        self.chroma[0]
            .capacity()
            .saturating_add(self.chroma[1].capacity())
            .saturating_add(self.y_bar.as_ref().map_or(0, Vec::capacity))
    }
}

pub(super) type Pair = Arc<Targets>;

#[derive(Clone, Copy, PartialEq)]
struct Key {
    radius: f32,
    epsilon_bits: u32,
    spread_gain: f32,
    pyramid: bool,
    detail_bits: u32,
}

impl Key {
    fn new(radius: f32, epsilon: f32, spread_gain: f32) -> Self {
        Self {
            radius,
            epsilon_bits: epsilon.to_bits(),
            spread_gain,
            pyramid: false,
            detail_bits: 0,
        }
    }

    fn pyramid(radius: f32, sensitivity: f32, detail_scale: f32) -> Self {
        Self {
            radius,
            epsilon_bits: sensitivity.to_bits(),
            spread_gain: 0.0,
            pyramid: true,
            detail_bits: detail_scale.to_bits(),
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
    fn get_or_build(
        &self,
        key: Key,
        retain: bool,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce() -> Option<Targets>,
    ) -> Option<Pair> {
        let hit = |slot: &Option<Entry>| {
            slot.as_ref()
                .filter(|e| e.key == key)
                .map(|e| Arc::clone(&e.pair))
        };
        {
            let slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            if let Some(pair) = hit(&slot) {
                return Some(pair);
            }
        }
        // Filtering uses Rayon. Never hold the lock during computation.
        // A failed or cancelled miss leaves the previous pair available.
        let pair = Arc::new(build()?);
        if is_cancelled(cancel) {
            return None;
        }
        let limit = if key.pyramid { PYRAMID_LIMIT } else { LIMIT };
        let caps = [
            pair.chroma[0].capacity(),
            pair.chroma[1].capacity(),
            pair.y_bar.as_ref().map_or(0, Vec::capacity),
        ];
        if retain && fits_limit(&caps, limit) {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            // Another thread may have finished the same work. Share it.
            if let Some(existing) = hit(&slot) {
                return Some(existing);
            }
            *slot = Some(Entry {
                key,
                pair: Arc::clone(&pair),
            });
        }
        Some(pair)
    }
}

/// Only temporary pairs may stop at the last native sample. Retained
/// targets must be reusable by a later pan anywhere on the same guide.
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

    pub(super) fn stronger_target(
        &self,
        radius: f32,
        epsilon: f32,
        scope: Scope,
        spread_gain: f32,
        cancel: Option<&AtomicBool>,
    ) -> Option<Pair> {
        let key = Key::new(radius, epsilon, spread_gain);
        let retain = scope.retain && fits(self.y.len(), self.y.len());
        self.stronger.get_or_build(key, retain, cancel, || {
            let rows = if retain { self.qh } else { scope.rows };
            self.guided_color(radius, epsilon, key.spread_gain, rows, cancel)
                .map(Targets::pair)
        })
    }
}

pub(super) fn cached_pyramid(
    planes: &DenoisePlanes,
    radius: f32,
    sensitivity: f32,
    detail_scale: f32,
    scope: Scope,
    cancel: Option<&AtomicBool>,
) -> Option<Pair> {
    let key = Key::pyramid(radius, sensitivity, detail_scale);
    let retain = scope.retain && fits_limit(&[planes.y.len(); 3], PYRAMID_LIMIT);
    planes.stronger.get_or_build(key, retain, cancel, || {
        let rows = if retain { planes.qh } else { scope.rows };
        super::chroma_pyramid::filter(planes, radius, sensitivity, detail_scale, rows, cancel)
    })
}

impl DenoiseApply<'_> {
    #[inline]
    pub(super) fn color_planes(&self) -> [&[f32]; 2] {
        match self.stronger.as_deref() {
            Some(t) => [&t.chroma[0], &t.chroma[1]],
            None => [&self.planes.default_cr, &self.planes.default_cb],
        }
    }

    #[inline]
    pub(super) fn y_bar_plane(&self) -> Option<&[f32]> {
        self.stronger.as_deref().and_then(|t| t.y_bar.as_deref())
    }

    #[inline]
    pub(crate) fn preserves_hue_on_clamp(&self) -> bool {
        self.edge_guard
            .as_ref()
            .is_some_and(|g| g.smooth_halo_guard)
    }
}

#[cfg(test)]
#[path = "stronger_tests.rs"]
mod tests;
