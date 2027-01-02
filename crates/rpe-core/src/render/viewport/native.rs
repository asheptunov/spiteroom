//! Prepare exact native reference samples once for all output planes.
use super::*;
use std::{borrow::Cow, sync::Arc};

pub(super) struct NativeRender<'a> {
    pub(super) plan: Plan,
    pub(super) head: Cow<'a, WorkingImage>,
    pub(super) references: Arc<ReferenceSamples>,
    window: Window,
    raw: &'a DecodedRaw,
    settings: &'a DevelopSettings,
    pipeline: DisplayPipeline<'a>,
}

impl<'a> NativeRender<'a> {
    pub(super) fn prepare(
        renderer: &'a CpuRenderer,
        head: &'a WorkingImage,
        raw: &'a DecodedRaw,
        settings: &'a DevelopSettings,
        window: Window,
        selected: Option<usize>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Self>> {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        let plan = checked_plan(head, raw, settings, window)?;
        let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
        let Some(head) = demosaic::matching(renderer, head, raw, settings, cancel) else {
            return Ok(None);
        };
        let Some(references) = head
            .auto_mask_references
            .resolve(renderer, &head, raw, settings, &pipeline, selected, cancel)?
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            plan,
            head,
            references,
            window,
            raw,
            settings,
            pipeline,
        }))
    }

    pub(super) fn render(
        &self,
        output: Option<&OutputTransform<'_>>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<RenderedImage>> {
        let Some(image) = develop_display_with_references(
            &self.head,
            self.raw,
            self.settings,
            &self.pipeline,
            false,
            output::Target::single(output),
            Some(&self.references),
            cancel,
        )?
        else {
            return Ok(None);
        };
        Ok(self.plan.finish(image, self.window, cancel))
    }

    pub(super) fn pair(
        &self,
        convert: &OutputTransform<'_>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<(RenderedImage, RenderedImage)>> {
        if pair::needs_separate_passes(
            self.head.width,
            self.head.height,
            Some(self.window),
            self.settings,
        ) {
            return output::separate_previews(
                |output| self.render(output, cancel),
                convert,
                cancel,
            );
        }
        let Some((original, display)) = pair::develop_pair(
            &self.head,
            self.raw,
            self.settings,
            &self.pipeline,
            convert,
            Some(&self.references),
            cancel,
        )?
        else {
            return Ok(None);
        };
        let pair = self
            .plan
            .finish(original, self.window, cancel)
            .zip(self.plan.finish(display, self.window, cancel));
        Ok(pair.filter(|_| !is_cancelled(cancel)))
    }
}
