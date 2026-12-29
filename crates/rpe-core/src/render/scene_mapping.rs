//! Linear scene gain applied after manual or AI noise reduction and before
//! user white balance. Every pass uses the coordinates of its own head.
use super::recovery_grid::Grid;
use super::scene_balance::{Balance, Model};
use super::scene_tone::local::{Field, Guide};
use super::{
    highlight_recovery::Plan, is_cancelled, scene_tone::Curve, smoothstep, AtomicBool, DecodedRaw,
    DevelopSettings, WorkingImage,
};
use crate::{AdaptiveToneVersion as Revision, V2Minor};
use std::sync::{Arc, OnceLock};

/// A completed sensor analysis belongs to a particular input and crop.
/// Populating it cannot change head equality or the cached camera samples.
#[derive(Clone, Debug, Default)]
pub(super) struct Cache {
    pub(super) original: Analysis,
    // Local profiles and upgraded built-in looks share the same unit-scale
    // SHORT neutral. Undo and comparison can still use the decoder scale.
    normalized: OnceLock<Arc<Analysis>>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Analysis {
    gains: Option<[f32; 3]>,
    plan: OnceLock<Arc<Plan>>,
    progressive_plan: OnceLock<Arc<Plan>>,
    weighted_plan: OnceLock<Arc<Plan>>,
    global_plan: OnceLock<Arc<Plan>>,
    grid: OnceLock<Arc<Grid>>,
    anchors: OnceLock<super::scene_tone::Anchors>,
    distributed: OnceLock<super::scene_tone::Anchors>,
    field: OnceLock<Arc<Field>>,
    median_field: OnceLock<Arc<Field>>,
    balance: OnceLock<Arc<Model>>,
}

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Analysis {
    pub(super) fn anchors(
        &self,
        raw: &DecodedRaw,
        revision: Revision,
        cancel: Option<&AtomicBool>,
    ) -> Option<super::scene_tone::Anchors> {
        // Undo can restore an earlier revision on the same preview head.
        let cache = if revision.distributed_anchors() {
            &self.distributed
        } else {
            &self.anchors
        };
        if let Some(value) = cache.get() {
            return Some(*value);
        }
        if raw.samples.len() < raw.width.checked_mul(raw.height)? || raw.samples.is_empty() {
            return None;
        }
        let value = super::scene_tone::Anchors::sample(
            &super::Frame::new(raw),
            super::roi(raw),
            self.gains
                .map_or(raw.metadata.wb_coeffs, |[r, g, b]| [r, g, b, g]),
            revision.distributed_anchors(),
            cancel,
        )?;
        Some(*cache.get_or_init(|| value))
    }

    fn balance(
        &self,
        head: &WorkingImage,
        raw: &DecodedRaw,
        cancel: Option<&AtomicBool>,
    ) -> Option<&Model> {
        if let Some(model) = self.balance.get() {
            return Some(model);
        }
        let wb = super::highlight_recovery::as_shot_wb(raw, self.gains);
        let model = Model::measure(head, raw, wb, cancel)?;
        Some(self.balance.get_or_init(|| Arc::new(model)))
    }

    fn grid(
        &self,
        head: &WorkingImage,
        raw: &DecodedRaw,
        cancel: Option<&AtomicBool>,
    ) -> Option<&Grid> {
        if let Some(grid) = self.grid.get() {
            return Some(grid);
        }
        let wb = super::highlight_recovery::as_shot_wb(raw, self.gains);
        let grid = Grid::build(head, raw, wb, cancel)?;
        if is_cancelled(cancel) {
            return None;
        }
        Some(self.grid.get_or_init(|| Arc::new(grid)))
    }

    fn resolve(
        &self,
        head: &WorkingImage,
        raw: &DecodedRaw,
        revision: Revision,
        cancel: Option<&AtomicBool>,
    ) -> Option<&Arc<Plan>> {
        // Undo and redo may switch revisions on the same settings-free head.
        let cache = match revision {
            Revision::Global => &self.global_plan,
            Revision::LocalContrast => &self.plan,
            Revision::LocalContrastV2 => &self.progressive_plan,
            Revision::LocalContrastV3
            | Revision::LocalContrastV4
            | Revision::LocalContrastV5
            | Revision::LocalContrastV6
            | Revision::LocalContrastV7
            | Revision::LocalContrastV8
            | Revision::LocalContrastV9
            | Revision::FixedRecoveryV9
            | Revision::LocalContrastV10
            | Revision::FixedRecoveryV10
            | Revision::LocalContrastV11
            | Revision::FixedRecoveryV11
            | Revision::LocalContrastV12
            | Revision::FixedRecoveryV12
            | Revision::LocalContrastV13
            | Revision::FixedRecoveryV13
            | Revision::FixedRecoveryV8
            | Revision::FixedRecovery => &self.weighted_plan,
        };
        if let Some(plan) = cache.get() {
            return Some(plan);
        }
        // A cancelled scan leaves the cache cold. Concurrent renders may
        // finish independently, but only one result is retained.
        let plan = Plan::build_for_tone(head, raw, revision, self.gains, cancel)?;
        if is_cancelled(cancel) {
            return None;
        }
        Some(cache.get_or_init(|| Arc::new(plan)))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Mapping<'a> {
    // Borrow the original head for pre-NR clipping evidence. No evidence plane or
    // per-mask copies, even with AI denoise or a cropped working head.
    source: Option<&'a WorkingImage>,
    curve: Curve,
    /// Since V2.2 this replaces the curve and its local guide.
    balance: Option<Balance<'a>>,
    guide: Option<Guide<'a>>,
    reconstruction: Option<&'a Arc<Plan>>,
    grid: Option<(&'a Grid, &'a WorkingImage)>,
    wb: Option<[f32; 3]>,
    // The display roll-off always follows Highlights. Only the sensor
    // repair can be held constant through zero and across local masks.
    fixed: bool,
    mix: f32,
}

impl<'a> Mapping<'a> {
    pub(super) fn prepare(
        head: &'a WorkingImage,
        raw: &DecodedRaw,
        s: &DevelopSettings,
        short_gains: Option<[f32; 3]>,
        local: Option<(f32, f32)>,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Self>> {
        if !s.uses_adaptive_tone() {
            return Some(None);
        }
        let (mut h, mut b) = (s.highlights, s.shadows);
        if let Some((highlights, shadows)) = local {
            if highlights == 0. && shadows == 0. {
                return Some(None);
            }
            h += highlights;
            b += shadows;
        } else if h == 0. && b == 0. && !crate::develop::uses_fixed_recovery(s) {
            return Some(None);
        }
        Self::build(head, raw, s, short_gains, (h, b), cancel).map(Some)
    }

    fn build(
        head: &'a WorkingImage,
        raw: &DecodedRaw,
        s: &DevelopSettings,
        short_gains: Option<[f32; 3]>,
        (h, b): (f32, f32),
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let mix = smoothstep(0., 1., -h * 0.01);
        let fixed = crate::develop::uses_fixed_recovery(s);
        let use_donors = !fixed && mix > 0.;
        let cache = &head.highlight_cache;
        let analysis = match short_gains {
            None => &cache.original,
            Some(_) => cache
                .normalized
                .get_or_init(|| {
                    Arc::new(Analysis {
                        gains: short_gains,
                        ..Default::default()
                    })
                })
                .as_ref(),
        };
        let curve = analysis
            .anchors(raw, s.adaptive_tone_version, cancel)?
            .curve(h, b);
        let curve = if s.adaptive_tone_version.joint_recovery() {
            curve.combined(raw, s)
        } else {
            curve
        };
        // X-Trans channels can plateau a few codes short of nominal white.
        // A shared plan may contain no exact clips at all on such a head.
        let (_, _, width, height) = super::roi(raw);
        // The grid estimates color in 6 × 6 cells on either sensor pattern.
        // Older revisions and other CFA periods retain their original plans.
        let grid = if use_donors
            && matches!(
                s.adaptive_tone_version,
                Revision::LocalContrastV9
                    | Revision::LocalContrastV10
                    | Revision::LocalContrastV11
                    | Revision::LocalContrastV12
                    | Revision::LocalContrastV13
            )
            && matches!(raw.metadata.cfa_dims(), (2, 2) | (6, 6))
        {
            Some(analysis.grid(head, raw, cancel)?)
        } else {
            None
        };
        let wb = (fixed
            || (use_donors
                && s.adaptive_tone_version.progressive_recovery()
                && raw.metadata.cfa_dims() == (6, 6)
                && width >= 6
                && height >= 6))
            .then(|| super::highlight_recovery::as_shot_wb(raw, analysis.gains));
        let mut reconstruction = None;
        if use_donors && grid.is_none() {
            // Bayer and sub-cell crops can share the original edge plan.
            let revision = if wb.is_some() {
                s.adaptive_tone_version
            } else if s.uses_local_tone() {
                Revision::LocalContrast
            } else {
                Revision::Global
            };
            let plan = analysis.resolve(head, raw, revision, cancel)?;
            let counts = plan.counts();
            if wb.is_some() || counts.all != 0 || counts.recovered_partial != 0 {
                reconstruction = Some(plan);
            }
        }
        let balance = match s.v2_minor {
            V2Minor::V2_0 | V2Minor::V2_1 => None,
            V2Minor::V2_2 => {
                let model = analysis.balance(head, raw, cancel)?;
                Some(Balance::new(model, head, raw).with_amounts(h, b))
            }
        };
        // The guide also stabilizes clipping evidence. Keep that
        // evidence the same on either side of the Highlights zero point.
        let guide =
            if s.uses_local_tone() && (wb.is_some() || (balance.is_none() && (h < 0. || b > 0.))) {
                let cache = if s.adaptive_tone_version.median_guide() {
                    &analysis.median_field
                } else {
                    &analysis.field
                };
                Some(Guide::prepare(head, raw, cache, curve, s, cancel)?)
            } else {
                None
            };
        Some(Self {
            source: (wb.is_some() && s.adaptive_tone_version.weighted_donors()).then_some(head),
            wb,
            guide,
            curve,
            balance,
            reconstruction,
            grid: grid.map(|g| (g, head)),
            fixed,
            mix,
        })
    }

    #[inline]
    fn shoulder(&self, x: usize, y: usize, camera: [f32; 3]) -> [f32; 3] {
        // Measure before noise reduction can move a clipped channel below
        // white. Apply the lift to the filtered pixel to avoid restoring noise.
        let sample = self
            .source
            .map_or(camera, |head| head.cam[y * head.width + x]);
        // Even the largest guide correction cannot push lower values into recovery.
        if sample.into_iter().any(|v| v > 0.84) {
            self.guide
                .as_ref()
                .map_or(sample, |g| g.shoulder(x, y, sample))
        } else {
            sample
        }
    }

    #[inline]
    pub(super) fn apply(&self, x: usize, y: usize, camera: [f32; 3]) -> [f32; 3] {
        let rgb = if self.fixed {
            // Two different colors can agree in the surviving channels.
            // Borrowing a neighbor's ratio across that edge can invert the hue.
            let wb = self.wb.expect("cast correction requires as-shot gains");
            super::highlight_recovery::recover_neutral(camera, wb, self.shoulder(x, y, camera))
        } else if let Some((grid, head)) = self.grid {
            // Denoising can move the last measured channel across the
            // shoulder. Infer only the lift from the unfiltered input.
            let sample = head.cam[y * head.width + x];
            // Neither color reconstruction nor the neutral fallback can
            // start below this level, even at the lowest sensor precision.
            if sample[0].max(sample[1]).max(sample[2]) > 0.84 {
                let plateau = self.wb.map(|wb| {
                    // X-Trans can plateau below the nominal sensor white.
                    // Preserve its continuous, pre-NR neutral reference when
                    // there is no stronger evidence of a colored light.
                    super::highlight_recovery::recover_neutral(
                        sample,
                        wb,
                        self.shoulder(x, y, sample),
                    )
                });
                let recovered = grid.recover(x, y, sample, plateau);
                std::array::from_fn(|i| camera[i] + self.mix * (recovered[i] - sample[i]))
            } else {
                camera
            }
        } else if let Some(plan) = &self.reconstruction {
            let evidence = self.wb.map(|wb| (wb, self.shoulder(x, y, camera)));
            let recovered = plan.apply_with_evidence(x, y, camera, evidence);
            std::array::from_fn(|i| camera[i] + self.mix * (recovered[i] - camera[i]))
        } else {
            camera
        };
        if let Some(balance) = &self.balance {
            return balance.apply(x, y, rgb);
        }
        if self.fixed && self.curve.is_identity() {
            return rgb;
        }
        match &self.guide {
            Some(guide) => guide.apply(self.curve, x, y, rgb),
            None => self.curve.apply(rgb),
        }
    }

    #[inline]
    pub(super) fn protect(&self, rgb: [f32; 3]) -> [f32; 3] {
        // Its compression above the pivot already covers the brightest tones.
        if self.balance.is_some() {
            return rgb;
        }
        roll_off(rgb, self.mix)
    }
}

/// Roll the brightest channel off with a common gain and unit slope at
/// the knee. Even fully saturated neutrals stay ordered as exposure rises.
#[inline]
fn roll_off(rgb: [f32; 3], recovery: f32) -> [f32; 3] {
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    if recovery > 0. && peak > 0.85 {
        let excess = peak - 0.85;
        let gain = (0.85 + excess / (1. + recovery * excess / 0.15)) / peak;
        return rgb.map(|v| v * gain);
    }
    rgb
}

#[path = "scene_masks.rs"]
mod masks;
pub(super) use masks::{combine_masks, MaskTone};

#[cfg(test)]
#[path = "color_support_tests.rs"]
mod color_support;

#[cfg(test)]
mod tests {
    use super::roll_off;
    use crate::test_support::plain_v2;

    #[test]
    fn measurements_are_lazy_and_cancelled_scans_can_retry() {
        use super::super::{tests::synth_raw, CpuRenderer, DevelopSettings, RenderParams};
        use super::{AtomicBool, V2Minor};
        let raw = synth_raw(96, 72, 4096, [1.; 4], None, |_, _| 512);
        let cpu = CpuRenderer::default();
        let head = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let mut edit = DevelopSettings {
            shadows: 40.,
            ..Default::default()
        };
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(head.highlight_cache.original.anchors.get().is_none());
        plain_v2(&mut edit);
        edit.v2_minor = V2Minor::V2_1;
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
            .unwrap();
        let cache = &head.highlight_cache.original;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.anchors.get().is_none());
        assert!(cache
            .anchors(
                &raw,
                edit.adaptive_tone_version,
                Some(&AtomicBool::new(true))
            )
            .is_none());
        assert!(cache.anchors.get().is_none());
        edit.adaptive_tone = true;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.anchors.get().is_some());
        assert!(cache.plan.get().is_none());
        assert!(cache.field.get().is_none());
        edit.set_adaptive_tone(false);
        edit.set_adaptive_tone(true);
        let stopped = AtomicBool::new(true);
        assert!(super::Mapping::prepare(&head, &raw, &edit, None, None, Some(&stopped)).is_none());
        assert!(cache.median_field.get().is_none());
        assert!(cache.distributed.get().is_none());
        edit.shadows = -80.;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.median_field.get().is_none());
        assert!(cache.distributed.get().is_some());
        edit.highlights = -20.;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.grid.get().is_some());
        assert!(cache.plan.get().is_none());
        edit.adaptive_tone_version = super::Revision::LocalContrastV8;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.plan.get().is_some());
        assert!(cache.field.get().is_some());
    }

    #[test]
    fn xtrans_revisions_borrow_the_head_and_reuse_only_completed_plans() {
        use super::super::{
            tests::{synth_raw, XTRANS},
            CpuRenderer, DevelopSettings, RenderParams,
        };
        use super::{Arc, AtomicBool, Mapping, Revision};

        let mut raw = synth_raw(96, 72, 4096, [1.; 4], None, |_, _| 4090);
        raw.metadata.cfa_pattern = XTRANS.into();
        raw.metadata.black_levels = vec![0.; 36];
        let cpu = CpuRenderer::default();
        let head = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let cache = &head.highlight_cache.original;
        let mut edit = DevelopSettings::default();
        plain_v2(&mut edit);
        edit.set_adaptive_tone(true);
        edit.highlights = -100.;
        edit.adaptive_tone_version = Revision::LocalContrastV8;
        edit.color_nr = 25.;
        cache
            .anchors(&raw, edit.adaptive_tone_version, None)
            .unwrap();
        let stopped = AtomicBool::new(true);
        assert!(Mapping::prepare(&head, &raw, &edit, None, None, Some(&stopped)).is_none());
        assert!(cache.weighted_plan.get().is_none());
        let global = Mapping::prepare(&head, &raw, &edit, None, None, None)
            .unwrap()
            .unwrap();
        let plan = cache.weighted_plan.get().unwrap();
        assert!(Arc::ptr_eq(global.reconstruction.as_ref().unwrap(), plan));
        assert!(std::ptr::eq(global.source.unwrap(), &head));
        assert!(cache.progressive_plan.get().is_none());
        for color in [0., 15., 25., 75., 100.] {
            edit.color_nr = color;
            let local = Mapping::prepare(&head, &raw, &edit, None, Some((10., 0.)), None)
                .unwrap()
                .unwrap();
            assert!(std::ptr::eq(local.source.unwrap(), &head));
            assert!(Arc::ptr_eq(local.reconstruction.as_ref().unwrap(), plan));
        }
        edit.adaptive_tone_version = Revision::LocalContrastV3;
        let previous = Mapping::prepare(&head, &raw, &edit, None, None, None)
            .unwrap()
            .unwrap();
        assert!(std::ptr::eq(previous.source.unwrap(), &head));
        assert!(Arc::ptr_eq(previous.reconstruction.as_ref().unwrap(), plan));
        edit.adaptive_tone_version = Revision::LocalContrastV2;
        let prior = Mapping::prepare(&head, &raw, &edit, None, None, None)
            .unwrap()
            .unwrap();
        assert!(prior.source.is_none());
        assert!(!Arc::ptr_eq(prior.reconstruction.as_ref().unwrap(), plan));
        assert!(Arc::ptr_eq(
            cache.progressive_plan.get().unwrap(),
            prior.reconstruction.as_ref().unwrap()
        ));
    }

    #[test]
    fn fixed_recovery_skips_the_donor_plan_and_keeps_signed_values() {
        use super::super::{
            tests::{synth_raw, XTRANS},
            CpuRenderer, DevelopSettings, RenderParams,
        };
        use super::{AtomicBool, Mapping};
        let mut raw = synth_raw(96, 72, 4096, [2., 1., 2., 1.], None, |_, _| 128);
        raw.metadata.cfa_pattern = XTRANS.into();
        raw.metadata.black_levels = vec![0.; 36];
        let cpu = CpuRenderer::default();
        let head = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let mut edit = DevelopSettings::default();
        plain_v2(&mut edit);
        edit.set_adaptive_tone(true);
        let cache = &head.highlight_cache.original;
        let prepare =
            |s: &DevelopSettings| Mapping::prepare(&head, &raw, s, None, None, None).unwrap();
        assert!(prepare(&edit).is_none());
        assert!(cache.anchors.get().is_none());
        assert!(edit.set_fixed_recovery(true));
        cache
            .anchors(&raw, edit.adaptive_tone_version, None)
            .unwrap();
        let stop = AtomicBool::new(true);
        assert!(Mapping::prepare(&head, &raw, &edit, None, None, Some(&stop)).is_none());
        assert!(cache.weighted_plan.get().is_none() && cache.median_field.get().is_none());
        let fixed = prepare(&edit).unwrap();
        assert!(fixed.reconstruction.is_none());
        assert!(cache.median_field.get().is_some());
        assert!(cache.field.get().is_none());
        let signed = [-0.1, 0.3, 0.55];
        assert_eq!(fixed.apply(4, 6, signed), signed);
        edit.highlights = -100.;
        let full = prepare(&edit).unwrap();
        assert!(full.apply(4, 6, signed)[0] < 0.);
        assert!(cache.weighted_plan.get().is_none());
        assert!(edit.set_fixed_recovery(false));
        let previous = prepare(&edit).unwrap();
        let grid = previous.grid.unwrap().0;
        assert!(edit.set_fixed_recovery(true));
        assert!(prepare(&edit).unwrap().grid.is_none());
        assert!(edit.set_fixed_recovery(false));
        assert!(std::ptr::eq(prepare(&edit).unwrap().grid.unwrap().0, grid));
        assert_eq!(previous.apply(4, 6, signed), full.apply(4, 6, signed));
        edit.highlights = 0.;
        assert!(prepare(&edit).is_none());
    }

    #[test]
    fn rolloff_is_continuous_and_preserves_neutral_and_colored_ramps() {
        let mut last = -1.;
        for i in 0..=800 {
            let v = i as f32 / 100.;
            let color = [v, v / 2., v / 4.];
            let out = roll_off(color, 1.);
            assert_eq!(out[0], out[1] * 2.);
            assert_eq!(out[0], out[2] * 4.);
            assert!(out[0] > last && out[0] < 1.);
            assert_eq!(roll_off([v; 3], 1.), [out[0]; 3]);
            assert_eq!(roll_off(color, 0.), color);
            if v <= 0.85 {
                assert_eq!(out, color);
            }
            last = out[0];
        }
    }
}

#[cfg(test)]
#[path = "scene_masks_tests.rs"]
mod mask_tests;
