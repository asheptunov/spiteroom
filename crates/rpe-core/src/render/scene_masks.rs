//! Current Adaptive tone composes Highlights, Shadows and Exposure in slider units.
//! Measure mask ranges on the global render, then blend the jointly
//! covered regions at feathered edges. Older edits add differences in display color.
use super::super::scene_balance::MASK_GAIN;
use super::super::LocalPass;
use super::{smoothstep, AtomicBool, DecodedRaw, DevelopSettings, Mapping, WorkingImage};
use crate::V2Minor;

pub(in crate::render) fn combine_masks(settings: &DevelopSettings) -> bool {
    settings.uses_adaptive_tone() && settings.adaptive_tone_version.combines_masks()
}

pub(in crate::render) struct MaskTone<'a, 'b> {
    template: Option<Mapping<'a>>,
    passes: Vec<&'b LocalPass<'a>>,
    /// Strength of Highlights and Shadows relative to the global sliders.
    gain: f64,
}

impl<'a, 'b> MaskTone<'a, 'b> {
    pub(in crate::render) fn prepare(
        head: &'a WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        short_gains: Option<[f32; 3]>,
        locals: &'b [LocalPass<'a>],
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Self>> {
        if !combine_masks(settings) {
            return Some(None);
        }
        let passes: Vec<_> = locals
            .iter()
            .filter(|p| p.tone_amounts != [0.; 3])
            .collect();
        if passes.is_empty() {
            return Some(None);
        }
        let gain = match settings.v2_minor {
            V2Minor::V2_0 | V2Minor::V2_1 => 1.,
            V2Minor::V2_2 => MASK_GAIN,
        };
        // A negative total may need highlight evidence even if no single
        // mask offsets the global Highlights value on its own. The guide
        // can also supply clipping evidence outside the tone adjustments.
        let mut h = settings.highlights;
        let mut s = settings.shadows;
        for p in &passes {
            h += gain as f32 * p.tone_amounts[0].min(0.);
            s += gain as f32 * p.tone_amounts[1].max(0.);
        }
        // Exposure alone needs no scene analysis. Positive Highlights or
        // negative Shadows can need a curve even if both extrema are zero.
        let template = if settings.highlights != 0.
            || settings.shadows != 0.
            || crate::develop::uses_fixed_recovery(settings)
            || passes
                .iter()
                .any(|p| p.tone_amounts[0] != 0. || p.tone_amounts[1] != 0.)
        {
            Some(Mapping::build(
                head,
                raw,
                settings,
                short_gains,
                (h, s),
                cancel,
            )?)
        } else {
            None
        };
        Some(Some(Self {
            template,
            passes,
            gain,
        }))
    }

    // Treat each feather as fractional area. With 30% and 80% coverage,
    // 30% receives both edits, 50% just the second and 20% neither.
    // Opacity scales slider amounts inside a region. Feeding the feather
    // itself to nonlinear highlight reconstruction can create a colored
    // band even when both endpoint colors are identical.
    #[inline]
    pub(in crate::render) fn render(
        &self,
        i: usize,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        draw: impl Fn(Option<&Mapping<'a>>, f32) -> [f32; 3],
    ) -> [f32; 3] {
        let mut start = 0.;
        let mut rgb = [0.; 3];
        loop {
            let mut end = 1.0_f32;
            let mut h = f64::from(settings.highlights);
            let mut s = f64::from(settings.shadows);
            let mut ev = 0_f64;
            for p in &self.passes {
                let coverage = p.coverage[i];
                if coverage > start {
                    end = end.min(coverage);
                    h += self.gain * f64::from(p.opacity) * f64::from(p.tone_amounts[0]);
                    s += self.gain * f64::from(p.opacity) * f64::from(p.tone_amounts[1]);
                    ev += f64::from(p.opacity) * f64::from(p.tone_amounts[2]);
                }
            }
            let mapping = self.at(h as f32, s as f32, raw, settings);
            let color = draw(mapping.as_ref(), ev as f32);
            rgb = if start == 0. {
                color
            } else {
                let weight = (end - start) / end;
                std::array::from_fn(|k| rgb[k] + (color[k] - rgb[k]) * weight)
            };
            if end >= 1. {
                return rgb;
            }
            start = end;
        }
    }

    #[inline]
    fn at(
        &self,
        h: f32,
        s: f32,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
    ) -> Option<Mapping<'a>> {
        let mut sample = self.template?;
        if h == 0. && s == 0. && !sample.fixed {
            return None;
        }
        sample.curve = sample.curve.with_controls(h, s, raw, settings);
        sample.balance = sample.balance.map(|b| b.with_amounts(h, s));
        sample.mix = smoothstep(0., 1., -h * 0.01);
        if sample.mix == 0. {
            sample.reconstruction = None;
            sample.grid = None;
        }
        sample.guide = if h < 0. || s > 0. || sample.fixed {
            sample.guide.map(|g| g.for_curve(sample.curve))
        } else {
            None
        };
        Some(sample)
    }
}
