//! Linear scene gain applied after manual or AI noise reduction and before
//! user white balance. Every pass uses the coordinates of its own head.
use super::scene_tone::local::{Field, Guide};
use super::{
    highlight_recovery::Plan, is_cancelled, scene_tone::Curve, smoothstep, AtomicBool, DecodedRaw,
    DevelopSettings, WorkingImage,
};
use std::sync::{Arc, OnceLock};

/// A completed sensor analysis belongs to a particular input and crop.
/// Populating it cannot change head equality or the cached camera samples.
#[derive(Clone, Debug, Default)]
pub(super) struct Cache {
    plan: OnceLock<Arc<Plan>>,
    progressive_plan: OnceLock<Arc<Plan>>,
    global_plan: OnceLock<Arc<Plan>>,
    anchors: OnceLock<super::scene_tone::Anchors>,
    field: OnceLock<Arc<Field>>,
}

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Cache {
    pub(super) fn anchors(
        &self,
        raw: &DecodedRaw,
        cancel: Option<&AtomicBool>,
    ) -> Option<super::scene_tone::Anchors> {
        if let Some(value) = self.anchors.get() {
            return Some(*value);
        }
        if raw.samples.len() < raw.width.checked_mul(raw.height)? || raw.samples.is_empty() {
            return None;
        }
        let value = super::scene_tone::Anchors::sample(
            &super::Frame::new(raw),
            super::roi(raw),
            raw.metadata.wb_coeffs,
            cancel,
        )?;
        Some(*self.anchors.get_or_init(|| value))
    }

    fn resolve(
        head: &WorkingImage,
        raw: &DecodedRaw,
        cover_edges: bool,
        progressive: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Arc<Plan>> {
        // Undo and redo may switch revisions on the same settings-free head.
        let cache = if progressive {
            &head.highlight_cache.progressive_plan
        } else if cover_edges {
            &head.highlight_cache.plan
        } else {
            &head.highlight_cache.global_plan
        };
        if let Some(plan) = cache.get() {
            return Some(Arc::clone(plan));
        }
        // A cancelled scan leaves the cache cold. Concurrent renders may
        // finish independently, but only one result is retained.
        let plan = Plan::build_for_tone(head, raw, cover_edges, progressive, cancel)?;
        if is_cancelled(cancel) {
            return None;
        }
        Some(Arc::clone(cache.get_or_init(|| Arc::new(plan))))
    }
}

pub(super) struct Mapping {
    curve: Curve,
    guide: Option<Guide>,
    reconstruction: Option<Arc<Plan>>,
    wb: Option<[f32; 3]>,
    mix: f32,
}

impl Mapping {
    pub(super) fn prepare(
        head: &WorkingImage,
        raw: &DecodedRaw,
        s: &DevelopSettings,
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
        } else if h == 0. && b == 0. {
            return Some(None);
        }
        let mix = smoothstep(0., 1., -h * 0.01);
        let curve = head.highlight_cache.anchors(raw, cancel)?.curve(h, b);
        // X-Trans channels can plateau a few codes short of nominal white.
        // A shared plan may contain no exact clips at all on such a head.
        let (_, _, width, height) = super::roi(raw);
        let wb = (mix > 0.
            && s.adaptive_tone_version == crate::AdaptiveToneVersion::LocalContrastV2
            && raw.metadata.cfa_dims() == (6, 6)
            && width >= 6
            && height >= 6)
            .then(|| super::highlight_recovery::as_shot_wb(raw));
        let mut reconstruction = None;
        if mix > 0. {
            let plan = Cache::resolve(head, raw, s.uses_local_tone(), wb.is_some(), cancel)?;
            let counts = plan.counts();
            if wb.is_some() || counts.all != 0 || counts.recovered_partial != 0 {
                reconstruction = Some(plan);
            }
        }
        let guide = if s.uses_local_tone() && (h < 0. || b > 0.) {
            Some(Guide::prepare(
                head,
                raw,
                &head.highlight_cache.field,
                curve,
                cancel,
            )?)
        } else {
            None
        };
        Some(Some(Self {
            wb,
            guide,
            curve,
            reconstruction,
            mix,
        }))
    }

    #[inline]
    pub(super) fn apply(&self, x: usize, y: usize, camera: [f32; 3]) -> [f32; 3] {
        let rgb = match &self.reconstruction {
            Some(plan) => {
                let evidence = self.wb.map(|wb| {
                    // Even the largest guide correction cannot move a
                    // sample below this fast path into recovery.
                    let shoulder = if camera.into_iter().any(|v| v > 0.84) {
                        self.guide
                            .as_ref()
                            .map_or(camera, |g| g.shoulder(x, y, camera))
                    } else {
                        camera
                    };
                    (wb, shoulder)
                });
                let recovered = plan.apply_with_evidence(x, y, camera, evidence);
                std::array::from_fn(|i| camera[i] + self.mix * (recovered[i] - camera[i]))
            }
            None => camera,
        };
        match &self.guide {
            Some(guide) => guide.apply(self.curve, x, y, rgb),
            None => self.curve.apply(rgb),
        }
    }

    #[inline]
    pub(super) fn protect(&self, rgb: [f32; 3]) -> [f32; 3] {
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

#[cfg(test)]
mod tests {
    use super::roll_off;

    #[test]
    fn measurements_are_lazy_and_cancelled_scans_can_retry() {
        use super::super::{tests::synth_raw, CpuRenderer, DevelopSettings, RenderParams};
        use super::AtomicBool;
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
        assert!(head.highlight_cache.anchors.get().is_none());
        edit.upgrade_process();
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
            .unwrap();
        let cache = &head.highlight_cache;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.anchors.get().is_none());
        assert!(cache.anchors(&raw, Some(&AtomicBool::new(true))).is_none());
        assert!(cache.anchors.get().is_none());
        edit.adaptive_tone = true;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.anchors.get().is_some());
        assert!(cache.plan.get().is_none());
        assert!(cache.field.get().is_none());
        edit.set_adaptive_tone(false);
        edit.set_adaptive_tone(true);
        let stopped = AtomicBool::new(true);
        assert!(super::Mapping::prepare(&head, &raw, &edit, None, Some(&stopped)).is_none());
        assert!(cache.field.get().is_none());
        edit.shadows = -80.;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.field.get().is_none());
        edit.highlights = -20.;
        cpu.render_working(&head, &raw, &edit, None).unwrap();
        assert!(cache.plan.get().is_some());
        assert!(cache.field.get().is_some());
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
