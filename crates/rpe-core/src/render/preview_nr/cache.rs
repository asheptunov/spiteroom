use super::*;
use std::mem::size_of;

const CACHE_LIMIT: usize = 32 * 1024 * 1024;

// Smaller than 1/3 resolution the luminance target already holds the fine
// band. Larger heads also need one scalar per pixel for Detail and Contrast.
fn fits_terminal(pixels: usize, ds: usize) -> bool {
    pixels
        <= CACHE_LIMIT
            / (size_of::<Pixel>()
                + size_of::<[f32; 2]>()
                + if ds < 4 { size_of::<f32>() } else { 0 })
}

// Every earlier color level has unit strength. Within the same final
// level only the last coefficient changes, so keep its unscaled difference.
// Recombine in the original order to keep the floating-point result exact.
pub(super) struct Terminal {
    pub step: usize,
    pub delta: Vec<[f32; 2]>,
}

impl Plan {
    pub(super) fn last_color_level(&self) -> (usize, f32) {
        self.levels()
            .last()
            .map_or((0, 0.), |(step, _, c)| (step, c))
    }
}

// The pyramid depends on as-shot gains, Color Detail and the reach of
// the filter. Color and Smoothness can share the last level on a drag.
// Retain one target on a fit head, independent of the number of slider edits.
#[derive(Default)]
pub(in crate::render) struct Cache(pub(super) Mutex<Option<Arc<Pyramid>>>);

// Only the original camera pixels define a head. Its memoized derivative
// neither participates in equality nor travels to a mutable scratch clone.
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

pub(super) struct Pyramid {
    pub(super) gains: [f32; 2],
    pub(super) color_variance: f32,
    pub(super) edge_variance: f32,
    pub(super) target: Vec<Pixel>,
    pub(super) terminal: Option<Terminal>,
    pub(super) fine: Option<Vec<f32>>,
}

impl Pyramid {
    fn matches(&self, plan: &Plan, gains: [f32; 2]) -> bool {
        if self.gains != gains {
            return false;
        }
        if plan.color == 0. {
            return true;
        }
        self.edge_variance == plan.edge_variance
            && (self.color_variance == plan.c_var
                || self
                    .terminal
                    .as_ref()
                    .is_some_and(|t| t.step == plan.last_color_level().0))
    }
}

impl Cache {
    pub(super) fn target(
        &self,
        working: &WorkingImage,
        plan: &Plan,
        gains: [f32; 2],
        store: bool,
        tune: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Arc<Pyramid>> {
        // A full-resolution or AI session never gets here. Bound retention
        // even for unusually large previews, and don't evict the global
        // target for an unrelated mask. Concurrent renders own their Arc.
        // 32 MiB at worst, including the optional fine band.
        let pixels = working.cam.len();
        let store = store && pixels <= 2 * 1024 * 1024;
        let mut changing_radius = false;
        {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(saved) = slot.as_ref() {
                if saved.matches(plan, gains) {
                    return Some(Arc::clone(saved));
                }
                // Pay for the extra two components only after a radius
                // change. Keep normal Luminance drags and stills compact.
                changing_radius = gains == saved.gains && plan.c_var != saved.color_variance;
            }
            if store {
                *slot = None;
            }
        }
        // Don't hold the mutex across the parallel pass or let a cancelled
        // build poison the next edit.
        let terminal = if store
            && changing_radius
            && plan.color > 0.
            && fits_terminal(pixels, working.downsample)
        {
            Some(plan.last_color_level().0)
        } else {
            None
        };
        let target = Arc::new(build(
            working,
            plan,
            gains,
            store || tune,
            terminal,
            cancel,
        )?);
        if is_cancelled(cancel) {
            return None;
        }
        if store {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&target));
        }
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{tests::synth_raw, CpuRenderer, ProcessVersion, RenderParams};

    #[test]
    fn chroma_storage_stays_in_the_per_head_budget() {
        for (ds, bytes) in [(2, 24), (3, 24), (4, 20), (8, 20)] {
            assert!(fits_terminal(CACHE_LIMIT / bytes, ds));
            assert!(!fits_terminal(CACHE_LIMIT / bytes + 1, ds));
        }
    }

    #[test]
    fn radius_drag_reuses_full_steps_and_matches_cold_filter_pixels() {
        let raw = synth_raw(161, 123, 4095, [2., 1., 1.5, 1.], None, |x, y| {
            (900 + (x * 19 + y * 13) % 131 + if x >= 70 { 500 } else { 0 }) as u16
        });
        for ds in [2, 3, 4, 6, 12] {
            let head = CpuRenderer::default()
                .working_image(
                    &raw,
                    &RenderParams {
                        downsample: ds,
                        region: None,
                    },
                    None,
                )
                .unwrap();
            let mut edit = DevelopSettings {
                process_version: ProcessVersion::V2,
                color_nr: 25.,
                luma_nr: 80.,
                luma_detail: 78.,
                luma_contrast: 20.,
                ..Default::default()
            };
            let filter = |s: &DevelopSettings, cache| {
                if cache {
                    Filter::prepare(&head, &raw, s, true, None)
                } else {
                    Filter::prepare(&head.clone(), &raw, s, false, None)
                }
                .unwrap()
                .unwrap()
            };
            let mut prev = filter(&edit, true);
            assert!(prev.data.terminal.is_none());
            let mut hits = 0;
            for (amount, smooth) in [
                (40., 50.),
                (48., 50.),
                (58., 50.),
                (65., 50.),
                (75., 50.),
                (88., 50.),
                (100., 50.),
                (100., 66.),
                (100., 100.),
                (8., 0.),
                (0., 0.),
            ] {
                edit.color_nr = amount;
                edit.color_smoothness = smooth;
                let warm = filter(&edit, true);
                let cold = filter(&edit, false);
                assert!(cold.data.terminal.is_none());
                if amount > 0. {
                    assert!(warm.data.terminal.is_some());
                    if Arc::ptr_eq(&warm.data, &prev.data) {
                        assert_ne!(prev.plan.c_var, warm.plan.c_var);
                        hits += 1;
                    }
                }
                for (i, &pixel) in head.cam.iter().enumerate() {
                    assert_eq!(
                        warm.pixel(i, pixel),
                        cold.pixel(i, pixel),
                        "ds={ds} color={amount}"
                    );
                }
                prev = warm;
            }
            assert!(hits >= 2);
            edit.color_nr = 8.;
            edit.color_detail = 90.;
            assert!(!Arc::ptr_eq(&prev.data, &filter(&edit, true).data));
        }
    }
}
