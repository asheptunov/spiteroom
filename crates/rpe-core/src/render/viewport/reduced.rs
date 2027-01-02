//! Region previews sampled on the same block grid as the whole-photo fit.

use super::*;

/// Develop a window in the oriented, downsampled photo's pixel coordinates.
///
/// Uses the same complete sensor blocks and spatial support as a whole-photo
/// render at this scale. The scaled frame omits trailing partial blocks.
/// Supports uncropped previews without AI denoise. Use the native
/// viewport path for a scale of one. Cancellation returns `Ok(None)`.
pub fn render_reduced(
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Window,
    scale: usize,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    render_with_cache(
        renderer,
        raw,
        settings,
        (window, scale),
        None,
        &ReferenceCache::default(),
        cancel,
    )
}

pub(super) fn render_with_cache(
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    (window, scale): (Window, usize),
    output: Option<&OutputTransform<'_>>,
    cache: &ReferenceCache,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let plan = plan(raw, settings, window, scale)
        .ok_or_else(|| CoreError::Decode("Invalid reduced preview window or settings.".into()))?;
    let Some(head) = renderer.working_image_for_settings(raw, &plan.params, settings, cancel)
    else {
        return Ok(None);
    };
    let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
    let Some(references) =
        cache.resolve(renderer, &head, raw, settings, &pipeline, None, cancel)?
    else {
        return Ok(None);
    };
    let Some(image) = develop_display_with_references(
        &head,
        raw,
        settings,
        &pipeline,
        false,
        output::Target::single(output),
        Some(&references),
        cancel,
    )?
    else {
        return Ok(None);
    };
    Ok(plan.finish(image, window, cancel))
}

/// Whether region previews can render this recipe on the reduced sensor grid.
pub fn supports_reduced(settings: &DevelopSettings) -> bool {
    supports(settings)
        && settings
            .crop
            .as_ref()
            .is_none_or(|crop| crop.is_full_frame())
}

fn plan(
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Window,
    scale: usize,
) -> Option<Plan> {
    if scale < 2 || !supports_reduced(settings) {
        return None;
    }
    let mut frame = Frame::new(raw, settings);
    frame.width /= scale;
    frame.height /= scale;
    let bounds = frame.bounds(window)?;
    let (x, y, w, h) = frame.sensor(bounds).region?;
    let params = RenderParams {
        downsample: scale,
        region: Some((x * scale, y * scale, w * scale, h * scale)),
    };
    let (params, trim) = padded_region(raw, settings, &params);
    Some(Plan {
        frame,
        bounds,
        params,
        trim,
    })
}

#[test]
fn reduced_eligibility_distinguishes_crop_from_full_frame() {
    let mut settings = DevelopSettings::default();
    assert!(supports_reduced(&settings));
    settings.crop = Some(crate::Crop::default());
    assert!(supports_reduced(&settings));
    settings.crop.as_mut().unwrap().width = 0.5;
    assert!(!supports_reduced(&settings));
    assert!(supports(&settings));
}
