//! Current Adaptive tone composes Highlights and Shadows in slider units.
//! Measure mask ranges on the global render, then evaluate the scene once
//! at the covered settings. Older edits add differences in display color.
use super::super::LocalPass;
use super::{smoothstep, AtomicBool, DecodedRaw, DevelopSettings, Mapping, Revision, WorkingImage};

pub(in crate::render) fn combine_masks(settings: &DevelopSettings) -> bool {
    settings.uses_adaptive_tone() && settings.adaptive_tone_version == Revision::LocalContrastV6
}

pub(in crate::render) struct MaskTone<'a, 'b> {
    template: Mapping<'a>,
    passes: Vec<&'b LocalPass<'a>>,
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
            .filter(|p| p.tone_amounts != [0.; 2])
            .collect();
        if passes.is_empty() {
            return Some(None);
        }
        // A negative total may need highlight evidence even if no single
        // mask offsets the global Highlights value on its own. Conversely
        // only positive Shadows or negative Highlights can need the guide.
        let mut h = settings.highlights;
        let mut s = settings.shadows;
        for p in &passes {
            h += p.tone_amounts[0].min(0.);
            s += p.tone_amounts[1].max(0.);
        }
        let template = Mapping::build(head, raw, settings, short_gains, (h, s), cancel)?;
        Some(Some(Self { template, passes }))
    }

    #[inline]
    pub(in crate::render) fn at(
        &self,
        i: usize,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
    ) -> Option<Mapping<'a>> {
        let mut h = f64::from(settings.highlights);
        let mut s = f64::from(settings.shadows);
        for p in &self.passes {
            let w = f64::from(p.opacity * p.coverage[i]);
            h += w * f64::from(p.tone_amounts[0]);
            s += w * f64::from(p.tone_amounts[1]);
        }
        let (h, s) = (h as f32, s as f32);
        if h == 0. && s == 0. {
            return None;
        }
        let mut sample = self.template;
        sample.curve = sample.curve.with_controls(h, s, raw, settings);
        sample.mix = smoothstep(0., 1., -h * 0.01);
        if sample.mix == 0. {
            sample.reconstruction = None;
        }
        sample.guide = if h < 0. || s > 0. {
            sample.guide.map(|g| g.for_curve(sample.curve))
        } else {
            None
        };
        Some(sample)
    }
}
