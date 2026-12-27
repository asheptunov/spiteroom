//! Native V2 Luminance works on the unedited camera buffer. Color and
//! subsequent edits can change without changing its signed correction.
use super::{dct, is_cancelled, Arc, AtomicBool, Luminance, WorkingImage};
use crate::develop::V2Minor;
use rayon::prelude::*;
use std::sync::Mutex;

// A 2560×1440 view, 128 pixels of overscan on each side and filter
// padding fit in one 20 MiB plane. Larger windows just compute directly.
const MAX_SAMPLES: usize = 20 * 1024 * 1024 / size_of::<f32>();

// The head owns the camera samples, stride, origin and reconstruction.
// The caller supplies the neutral gains, noise spectrum and normalized
// controls. The signed Color blend is applied separately on every render.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::render) struct Key {
    gains: [u32; 2],
    controls: Luminance,
    spectrum: dct::Spectrum,
    minor: V2Minor,
}

impl Key {
    pub(in crate::render) fn new(
        wb: [f32; 2],
        controls: Luminance,
        spectrum: dct::Spectrum,
        minor: V2Minor,
    ) -> Self {
        Self {
            gains: wb.map(f32::to_bits),
            controls,
            spectrum,
            minor,
        }
    }
}

type Plane = Arc<Vec<f32>>;

#[derive(Default)]
pub(in crate::render) struct Cache(Mutex<Option<(Key, Plane)>>);

impl Cache {
    fn get_or_build(
        &self,
        key: Key,
        global: bool,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce() -> Option<Vec<f32>>,
    ) -> Option<Plane> {
        let hit = |slot: &Option<(Key, Plane)>| {
            slot.as_ref()
                .filter(|(k, _)| *k == key)
                .map(|(_, plane)| Arc::clone(plane))
        };
        {
            let slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            if let Some(plane) = hit(&slot) {
                return Some(plane);
            }
        }
        // Never wait on Rayon with the cache locked. A local pass can read
        // a matching global correction but must not evict it.
        let plane = Arc::new(build()?);
        if global && plane.capacity() <= MAX_SAMPLES {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            if let Some(existing) = hit(&slot) {
                return Some(existing);
            }
            *slot = Some((key, Arc::clone(&plane)));
        }
        (!is_cancelled(cancel)).then_some(plane)
    }
}

/// `filter` gets the neutral brightness of the head and its origin.
pub(in crate::render) fn cached(
    head: &WorkingImage,
    key: Key,
    global: bool,
    cancel: Option<&AtomicBool>,
    filter: impl FnOnce(&[f32], (usize, usize)) -> Option<Vec<f32>>,
) -> Option<Plane> {
    let wb = key.gains.map(f32::from_bits);
    let build = || {
        let mut y = vec![0.; head.cam.len()];
        y.par_chunks_mut(head.width)
            .zip(head.cam.par_chunks(head.width))
            .try_for_each(|(line, pixels)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (v, p) in line.iter_mut().zip(pixels) {
                    *v = (wb[0] * p[0] + 2. * p[1] + wb[1] * p[2]) * 0.25;
                }
                Some(())
            })?;
        filter(&y, (head.origin.0 as usize, head.origin.1 as usize))
    };
    // Whole-image renders, including export, never pin another plane.
    if (head.width, head.height) == head.full_dims || head.cam.len() > MAX_SAMPLES {
        return build().map(Arc::new);
    }
    head.preview_filter
        .native_luma
        .get_or_build(key, global, cancel, build)
}

#[cfg(test)]
#[path = "luma_cache_tests.rs"]
mod tests;
