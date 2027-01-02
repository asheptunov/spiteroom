//! Shared geometry for original and transformed viewport pairs.
use super::*;

/// Return (original sRGB, transformed display) from a cached preview.
/// Pass the same native window used by [params], or None for a whole preview.
/// Both outputs use identical geometry. Errors and cancellation discard both.
/// Large crops can use two passes to bound temporary storage before geometry.
pub fn render_preview_pair(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Option<Window>,
    convert: &OutputTransform<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<(RenderedImage, RenderedImage)>> {
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let native = window
        .map(|w| checked_plan(head, raw, settings, w))
        .transpose()?
        .zip(window);
    if native.is_none() && (head.origin != (0., 0.) || (head.width, head.height) != head.full_dims)
    {
        return Err(CoreError::Decode(
            "A whole preview needs the entire cached image.".into(),
        ));
    }
    // A full-resolution fallback (e.g. AI) can be much larger than its
    // visible crop. Limit the extra untrimmed sRGB plane to 32 MiB. For
    // larger crops finish geometry before allocating the device image.
    if needs_separate_passes(head.width, head.height, window, settings) {
        let render = |output: Option<&OutputTransform<'_>>| match window {
            Some(w) => render_checked_with_output(renderer, head, raw, settings, w, output, cancel),
            None => renderer.render_working_with_output(head, raw, settings, output, cancel),
        };
        return output::separate_previews(render, convert, cancel);
    }
    let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
    let Some(head) = demosaic::matching(renderer, head, raw, settings, cancel) else {
        return Ok(None);
    };
    let mut original = RenderedImage {
        width: head.width,
        height: head.height,
        rgba: vec![0; 4 * head.width * head.height],
    };
    let target = output::Target {
        convert: Some(convert),
        original: Some(&mut original),
    };
    let references = if native.is_some() {
        let Some(references) = head
            .auto_mask_references
            .resolve(renderer, &head, raw, settings, &pipeline, None, cancel)?
        else {
            return Ok(None);
        };
        Some(references)
    } else {
        None
    };
    let Some(display) = develop_display_with_references(
        &head,
        raw,
        settings,
        &pipeline,
        false,
        target,
        references.as_deref(),
        cancel,
    )?
    else {
        return Ok(None);
    };
    let finish = |image| {
        if is_cancelled(cancel) {
            return None;
        }
        match &native {
            Some((plan, window)) => plan.finish(image, *window, cancel),
            None => Some(apply_geometry(image, raw.metadata.orientation, settings)),
        }
    };
    let pair = finish(original).zip(finish(display));
    Ok(pair.filter(|_| !is_cancelled(cancel)))
}

pub(in crate::render) fn needs_separate_passes(
    width: usize,
    height: usize,
    window: Option<Window>,
    settings: &DevelopSettings,
) -> bool {
    const LIMIT: usize = 32 * 1024 * 1024 / 4;
    let pixels = width.saturating_mul(height);
    match window {
        Some((_, _, w, h)) => pixels.saturating_sub(w.saturating_mul(h)) > LIMIT,
        None => pixels > LIMIT && settings.crop.as_ref().is_some_and(|c| !c.is_full_frame()),
    }
}
