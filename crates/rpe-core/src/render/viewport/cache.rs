//! Reuse a completed sensor guide when the user pans a native preview.

use super::{demosaic, is_cancelled, supports, CpuRenderer, RenderParams, WorkingImage};
use crate::{denoise::DenoisePlanes, DecodedRaw, DevelopSettings};
use std::sync::{atomic::AtomicBool, Arc, Weak};

/// One native camera head and its whole-ROI denoise guide. A 50 MP photo
/// retains about 60 MiB for the guide, or 72 MiB with Bayer Nyquist data.
/// Up to one additional Color target can be retained, capped at 32 MiB for
/// legacy planes or 48 MiB for Levels.
/// When the rectangle changes, move the guide and drop the previous RGB
/// buffer before building its replacement. No asset history is retained.
#[derive(Default)]
pub struct NativeHeadCache {
    // Weak keeps the allocation identity unique without retaining any
    // samples. Arc::make_mut detaches even if this is the only weak ref.
    source: Weak<DecodedRaw>,
    key: Option<GuideKey>,
    head: Option<(RenderParams, WorkingImage)>,
    // A cancelled camera fill can leave a complete guide here. The head
    // and this slot never own planes simultaneously.
    pending: Option<Arc<DenoisePlanes>>,
    progressive_levels: bool,
    references: super::ReferenceCache,
}

#[derive(PartialEq)]
struct GuideKey {
    sampling: demosaic::GuideSampling,
    lens: bool,
    radius: f32,
    epsilon: f32,
}

impl GuideKey {
    fn new(
        renderer: &CpuRenderer,
        raw: &DecodedRaw,
        params: &RenderParams,
        settings: &DevelopSettings,
    ) -> Option<Self> {
        if params.downsample != 1 || params.region.is_none() || !supports(settings) {
            return None;
        }
        // The immutable source binds the full ROI, CFA, black levels,
        // as-shot gains and samples. Both reconstructions use the same
        // block guide. Only these calibration terms enter its preparation.
        Some(Self {
            sampling: demosaic::guide_sampling(raw, params, settings),
            lens: demosaic::lens_opcodes(raw, settings).is_some(),
            radius: renderer.calibration.chroma_nr_radius,
            epsilon: renderer.calibration.chroma_nr_epsilon,
        })
    }
}

impl NativeHeadCache {
    /// Prioritize the first visible window by filtering just the needed rows
    /// of native Color Levels. Later pans reuse or extend that exact prefix.
    pub fn progressive_preview() -> Self {
        Self {
            progressive_levels: true,
            ..Self::default()
        }
    }

    /// Whether the current head already covers these exact sensor bounds.
    pub fn matches(
        &self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        params: &RenderParams,
        settings: &DevelopSettings,
    ) -> bool {
        self.source.ptr_eq(&Arc::downgrade(raw))
            && self.key == GuideKey::new(renderer, raw, params, settings)
            && self.head.as_ref().is_some_and(|(cached, head)| {
                cached == params && head.matches_demosaic(raw, settings)
            })
    }

    /// Develop a reduced tile on the same source and retain only the latest
    /// grid's exact Auto Mask samples between tiles.
    pub fn render_reduced(
        &mut self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        settings: &DevelopSettings,
        window: super::Window,
        scale: usize,
        cancel: Option<&AtomicBool>,
    ) -> crate::Result<Option<super::RenderedImage>> {
        self.render_reduced_with_output(renderer, raw, settings, (window, scale), None, cancel)
    }

    /// Apply the display transform before quantizing each reduced tile.
    pub fn render_reduced_with_output(
        &mut self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        settings: &DevelopSettings,
        (window, scale): (super::Window, usize),
        output: Option<&super::OutputTransform<'_>>,
        cancel: Option<&AtomicBool>,
    ) -> crate::Result<Option<super::RenderedImage>> {
        let source = Arc::downgrade(raw);
        if !self.source.ptr_eq(&source) {
            *self = Self {
                source,
                progressive_levels: self.progressive_levels,
                ..Self::default()
            };
        }
        super::reduced::render_with_cache(
            renderer,
            raw,
            settings,
            (window, scale),
            output,
            &self.references,
            cancel,
        )
    }

    /// Supply the result of [super::params] and the same immutable RAW
    /// on each pan. Cancelled or unsupported requests return no head.
    pub fn prepare(
        &mut self,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        params: &RenderParams,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<&WorkingImage> {
        let key = GuideKey::new(renderer, raw, params, settings);
        if key.is_none() {
            *self = Self {
                progressive_levels: self.progressive_levels,
                ..Self::default()
            };
            return None;
        }
        let source = Arc::downgrade(raw);
        if !self.source.ptr_eq(&source) || self.key != key {
            *self = Self {
                source,
                key,
                progressive_levels: self.progressive_levels,
                ..Self::default()
            };
        }
        if is_cancelled(cancel) {
            return None;
        }
        if !self.matches(renderer, raw, params, settings) {
            if let Some((_, old)) = self.head.take() {
                self.pending = old.denoise;
            }
            let mut head = renderer.working_image_with_guide(
                raw,
                params,
                settings,
                cancel,
                &mut self.pending,
            )?;
            if self.progressive_levels {
                if let Some(guide) = &mut head.denoise {
                    if let Some(guide) = Arc::get_mut(guide) {
                        guide.use_progressive_levels();
                    }
                }
            }
            head.auto_mask_references = self.references.share();
            self.head = Some((*params, head));
        }
        self.head.as_ref().map(|(_, head)| head)
    }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
