//! Linear scene gain applied after manual or AI noise reduction and before
//! user white balance. Every pass uses the coordinates of its own head.
use super::{
    highlight_recovery::Plan, is_cancelled, scene_tone::Curve, smoothstep, AtomicBool, DecodedRaw,
    DevelopSettings, WorkingImage,
};
use std::sync::{Arc, OnceLock};

/// A completed sensor analysis belongs to a particular input and crop.
/// Populating it cannot change head equality or the cached camera samples.
#[derive(Clone, Debug, Default)]
pub(super) struct Cache(OnceLock<Arc<Plan>>);

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Cache {
    fn resolve(
        head: &WorkingImage,
        raw: &DecodedRaw,
        cancel: Option<&AtomicBool>,
    ) -> Option<Arc<Plan>> {
        let cache = &head.highlight_cache.0;
        if let Some(plan) = cache.get() {
            return Some(Arc::clone(plan));
        }
        // A cancelled scan leaves the cache cold. Concurrent renders may
        // finish independently, but only one result is retained.
        let plan = Plan::build(head, raw, cancel)?;
        if is_cancelled(cancel) {
            return None;
        }
        Some(Arc::clone(cache.get_or_init(|| Arc::new(plan))))
    }
}

pub(super) struct Mapping {
    curve: Curve,
    reconstruction: Option<Arc<Plan>>,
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
        let mut reconstruction = None;
        if mix > 0. {
            let plan = Cache::resolve(head, raw, cancel)?;
            let counts = plan.counts();
            if counts.all != 0 || counts.recovered_partial != 0 {
                reconstruction = Some(plan);
            }
        }
        Some(Some(Self {
            curve: head.scene_anchors.curve(h, b),
            reconstruction,
            mix,
        }))
    }

    #[inline]
    pub(super) fn apply(&self, x: usize, y: usize, camera: [f32; 3]) -> [f32; 3] {
        let rgb = match &self.reconstruction {
            Some(plan) => {
                let recovered = plan.apply(x, y, camera);
                std::array::from_fn(|i| camera[i] + self.mix * (recovered[i] - camera[i]))
            }
            None => camera,
        };
        self.curve.apply(rgb)
    }
}
