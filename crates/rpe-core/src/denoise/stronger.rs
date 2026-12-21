//! A native guide can move between viewports. Keep one exact guided
//! pair with the guide, independent of the reconstruction and later edits.
use super::{is_cancelled, AtomicBool, DenoiseApply, DenoisePlanes};
use std::sync::{Arc, Mutex};

const LIMIT: usize = 32 * 1024 * 1024;
pub(super) type Pair = Arc<[Vec<f32>; 2]>;

#[derive(Clone, Copy, PartialEq)]
struct Key {
    radius: usize,
    epsilon_bits: u32,
    limit_spread: bool,
}

impl Key {
    fn new(radius: usize, epsilon: f32, limit_spread: bool) -> Self {
        Self {
            radius,
            epsilon_bits: epsilon.to_bits(),
            limit_spread: limit_spread && radius > super::spread::DEFAULT_RADIUS,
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

fn fits(a: usize, b: usize) -> bool {
    a.saturating_add(b) <= LIMIT / size_of::<f32>()
}

impl Cache {
    fn get_or_build(
        &self,
        key: Key,
        retain: bool,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce() -> Option<[Vec<f32>; 2]>,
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
        if retain && fits(pair[0].capacity(), pair[1].capacity()) {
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

impl DenoisePlanes {
    pub(crate) fn retained_bytes(&self) -> usize {
        let values = [
            &self.y,
            &self.raw_cr,
            &self.raw_cb,
            &self.default_cr,
            &self.default_cb,
        ]
        .into_iter()
        .map(Vec::capacity)
        .sum::<usize>();
        let slot = self.stronger.0.lock().unwrap_or_else(|e| e.into_inner());
        let extra = slot
            .as_ref()
            .map_or(0, |e| e.pair[0].capacity() + e.pair[1].capacity());
        (values + extra) * size_of::<f32>()
    }

    #[cfg(test)]
    pub(crate) fn retained_color(&self) -> std::sync::Weak<[Vec<f32>; 2]> {
        let slot = self.stronger.0.lock().unwrap_or_else(|e| e.into_inner());
        Arc::downgrade(&slot.as_ref().unwrap().pair)
    }

    pub(super) fn stronger_target(
        &self,
        radius: usize,
        epsilon: f32,
        retain: bool,
        limit_spread: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Pair> {
        let key = Key::new(radius, epsilon, limit_spread);
        self.stronger.get_or_build(key, retain, cancel, || {
            self.guided_color(
                radius,
                epsilon,
                if key.limit_spread { radius } else { 0 },
                cancel,
            )
        })
    }
}

impl DenoiseApply<'_> {
    #[inline]
    pub(super) fn color_planes(&self) -> [&[f32]; 2] {
        match self.stronger.as_deref() {
            Some([cr, cb]) => [cr, cb],
            None => [&self.planes.default_cr, &self.planes.default_cb],
        }
    }
}

#[cfg(test)]
#[path = "stronger_tests.rs"]
mod tests;
