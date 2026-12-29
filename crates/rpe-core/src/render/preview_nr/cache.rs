use super::*;
use std::mem::size_of;

const CACHE_LIMIT: usize = 32 * 1024 * 1024;

// Smaller than 1/3 resolution the luminance target already holds the fine
// band. Larger heads also need one scalar per pixel for Detail and Contrast.
fn terminal_len(pixels: usize, ds: usize) -> usize {
    let base = size_of::<Pixel>() + if ds < 4 { size_of::<f32>() } else { 0 };
    let remaining = CACHE_LIMIT.saturating_sub(pixels.saturating_mul(base));
    pixels.min(remaining / size_of::<[f32; 2]>())
}

// Every earlier color level has unit strength. Within the same final
// level only the last coefficient changes, so keep its unscaled difference.
// Recombine in the original order to keep the floating-point result exact.
pub(super) struct Terminal {
    pub step: usize,
    pub delta: Vec<[f32; 2]>,
    pub width: usize,
    pub noise_scale: f32,
}

impl Terminal {
    #[inline]
    pub(super) fn at(&self, data: &Pyramid, i: usize) -> [f32; 2] {
        if let Some(delta) = self.delta.get(i) {
            return *delta;
        }
        let [_, dr, db] = low_pass(
            &data.target,
            self.width,
            i % self.width,
            i / self.width,
            self.step,
            self.noise_scale,
            data.edge_variance,
        );
        [dr, db]
    }
}

impl Plan {
    fn terminal_prefix(&self, pixels: usize, ds: usize) -> Option<(usize, usize)> {
        let (step, y, _) = self.levels().last()?;
        let count = terminal_len(pixels, ds);
        // Sampling a missing difference from the saved pyramid is exact
        // only if the final pass did not update its Y values in place.
        (count == pixels || (self.smooth_color_steps && y == 0.)).then_some((step, count))
    }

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
pub(in crate::render) struct Cache {
    pub(super) pyramid: Mutex<Option<Arc<Pyramid>>>,
    pub(in crate::render) blend: crate::render::blend_cache::Cache,
    // Separate from the local mask endpoint, so a mask edit can use both.
    pub(in crate::render) filtered: crate::render::blend_cache::Cache,
    // Native windows have no pyramid. Keep their correction with the
    // immutable camera buffer, separate from the guide shared across pans.
    pub(in crate::render) native_luma: crate::render::manual::luma_cache::Cache,
}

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
    pub(super) v2_0: bool,
    pub(super) color_variance: f32,
    pub(super) edge_variance: f32,
    pub(super) reach: Option<denoise::Reach>,
    pub(super) target: Vec<Pixel>,
    pub(super) terminal: Option<Terminal>,
    pub(super) fine: Option<Vec<f32>>,
}

impl Pyramid {
    fn matches(&self, plan: &Plan, gains: [f32; 2]) -> bool {
        if self.gains != gains || self.v2_0 != plan.v2_0 {
            return false;
        }
        if plan.color == 0. {
            return true;
        }
        if plan.reach.is_some() || self.reach.is_some() {
            return self.reach == plan.reach;
        }
        // Whole-radius edits rarely change levels during a drag. Keep their
        // cached result cheap on unrelated edits, even after switching history.
        if !plan.smooth_color_steps
            && self
                .terminal
                .as_ref()
                .is_some_and(|t| t.delta.len() < self.target.len())
        {
            return false;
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
    pub(in crate::render) const MAX_PYRAMID_PIXELS: usize = 2 * 1024 * 1024;

    pub(super) fn target(
        &self,
        (working, raw): (&WorkingImage, &DecodedRaw),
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
        let store = store && pixels <= Self::MAX_PYRAMID_PIXELS;
        let mut changing_radius = false;
        {
            let mut slot = self.pyramid.lock().unwrap_or_else(|e| e.into_inner());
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
        let terminal = if store && changing_radius && plan.color > 0. {
            plan.terminal_prefix(pixels, working.downsample)
        } else {
            None
        };
        let target = Arc::new(build(
            working,
            raw,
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
            *self.pyramid.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&target));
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
            let fit = CACHE_LIMIT / bytes;
            assert_eq!(terminal_len(fit, ds), fit);
            for n in [fit + 1, 2 * 1024 * 1024] {
                let len = terminal_len(n, ds);
                let used = n * (bytes - 8) + len * 8;
                assert!(len < n && used <= CACHE_LIMIT && used + 8 > CACHE_LIMIT);
            }
        }
        // At a very coarse scale, the last Color pass can still change
        // luminance. Such a level is reusable only if every delta fits.
        let plan = Plan::new(&DevelopSettings::default(), 18).unwrap();
        let n = CACHE_LIMIT / 20;
        assert_eq!(plan.terminal_prefix(n, 18), Some((1, n)));
        assert_eq!(plan.terminal_prefix(n + 1, 18), None);
        for ds in [3, 4] {
            let mut edit = DevelopSettings::default();
            edit.upgrade_process();
            edit.smooth_halo_guard = false;
            edit.smooth_color_steps = false;
            assert!(Plan::new(&edit, ds)
                .unwrap()
                .terminal_prefix(1_800_000, ds)
                .is_none());
            edit.smooth_color_steps = true;
            let plan = Plan::new(&edit, ds).unwrap();
            let (step, len) = plan.terminal_prefix(1_800_000, ds).unwrap();
            assert!(len > 0 && len < 1_800_000);
            assert_eq!(step, plan.last_color_level().0);
        }
    }

    #[test]
    fn partial_terminal_matches_cold_pixels_on_both_sides_of_a_row_split() {
        let raw = synth_raw(161, 123, 4095, [2., 1., 1.5, 1.], None, |x, y| {
            (900 + (x * 19 + y * 13) % 131 + if x >= 70 { 500 } else { 0 }) as u16
        });
        for ds in [3, 4] {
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
            let edit = DevelopSettings {
                process_version: ProcessVersion::V2,
                v2_minor: crate::V2Minor::LATEST,
                smooth_color_steps: true,
                color_nr: 60.,
                luma_nr: 80.,
                luma_detail: 78.,
                luma_contrast: 20.,
                ..Default::default()
            };
            let cold = Filter::prepare(&head, &raw, &edit, false, None)
                .unwrap()
                .unwrap();
            let (step, y, _) = cold.plan.levels().last().unwrap();
            assert_eq!(y, 0.);
            for count in [0, head.width * 2 + 7] {
                let data = Arc::new(
                    build(
                        &head,
                        &raw,
                        &cold.plan,
                        cold.data.gains,
                        true,
                        Some((step, count)),
                        None,
                    )
                    .unwrap(),
                );
                assert_eq!(data.terminal.as_ref().unwrap().delta.capacity(), count);
                let prior = DevelopSettings {
                    smooth_color_steps: false,
                    color_nr: 50.,
                    ..edit.clone()
                };
                assert!(!data.matches(&Plan::new(&prior, ds).unwrap(), data.gains));
                *head.preview_filter.pyramid.lock().unwrap() = Some(Arc::clone(&data));
                let stop = AtomicBool::new(true);
                assert!(Filter::prepare(&head, &raw, &edit, true, Some(&stop)).is_none());
                for color in [60., 50., 0.] {
                    let s = DevelopSettings {
                        color_nr: color,
                        ..edit.clone()
                    };
                    let warm = Filter::prepare(&head, &raw, &s, true, None)
                        .unwrap()
                        .unwrap();
                    assert!(Arc::ptr_eq(&data, &warm.data));
                    assert_eq!(warm.last_color == 0., color == 0.);
                    let fresh = Filter::prepare(&head.clone(), &raw, &s, false, None)
                        .unwrap()
                        .unwrap();
                    for (i, &pixel) in head.cam.iter().enumerate() {
                        assert_eq!(warm.pixel(i, pixel), fresh.pixel(i, pixel));
                    }
                }
            }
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
                v2_minor: crate::V2Minor::LATEST,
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
