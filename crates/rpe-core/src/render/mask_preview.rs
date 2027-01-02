//! Share the exact mask raster used by a whole-photo preview with its overlay.
use super::*;

pub(super) struct Prepared<'a> {
    pub working: &'a WorkingImage,
    pub denoise: Option<ManualNr<'a>>,
    pub scene: Option<scene_mapping::Mapping<'a>>,
    pub haze: Option<haze::Pass>,
    pub locals: Vec<LocalPass<'a>>,
    selected: Option<Selection>,
}

enum Selection {
    Local(usize),
    // An identity or transparent mask has no local pass but can still be edited.
    OverlayOnly(Vec<f32>),
}

impl<'a> Prepared<'a> {
    pub(super) fn new(
        working: &'a WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        pipeline: &DisplayPipeline<'_>,
        index: Option<usize>,
        references: Option<&ReferenceSamples>,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let denoise = blend_cache::global(working, raw, settings, pipeline.calib, cancel)?;
        let scene = scene_mapping::Mapping::prepare(
            working,
            raw,
            settings,
            pipeline.short_gains,
            None,
            cancel,
        )?;
        let haze = haze::Pass::prepare(working, raw, settings, pipeline, cancel)?;
        let needs_pixels = settings.masks.iter().any(Mask::needs_pixels)
            || index
                .and_then(|i| settings.masks.get(i))
                .is_some_and(Mask::coverage_needs_pixels);
        let pixels = needs_pixels.then(|| {
            pre_local_pixels(
                working,
                settings,
                denoise.as_ref(),
                pipeline,
                scene.as_ref(),
                haze.as_ref(),
            )
        });
        let pixels = pixels
            .as_deref()
            .map(|disp| MaskPixels { disp, references });
        let mut locals = Vec::new();
        let mut selected = None;
        let mut source = blend_cache::Source::new(working);
        for (i, mask) in settings.masks.iter().enumerate() {
            if is_cancelled(cancel) {
                return None;
            }
            if let Some(pass) =
                LocalPass::build(mask, &mut source, raw, settings, pipeline, pixels, cancel)
            {
                if Some(i) == index {
                    selected = Some(Selection::Local(locals.len()));
                }
                locals.push(pass);
            } else if Some(i) == index {
                if is_cancelled(cancel) {
                    return None;
                }
                selected = Some(Selection::OverlayOnly(resolve_mask_coverage(
                    mask, working, raw, settings, pixels,
                )));
            }
        }
        Some(Self {
            working,
            denoise,
            scene,
            haze,
            locals,
            selected,
        })
    }

    // The local raster is no longer needed by sharpening. Move it into the
    // overlay, dropping the other passes before applying geometry.
    fn into_coverage(mut self) -> Option<Vec<f32>> {
        match self.selected? {
            Selection::Local(i) => Some(self.locals.swap_remove(i).coverage),
            Selection::OverlayOnly(v) => Some(v),
        }
    }
}

/// Independent coverage for callers without an active photo pass.
/// Return the sensor-aligned plane so whole photos and windows can each
/// apply their own geometry once.
pub(super) fn coverage(
    renderer: &CpuRenderer,
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    mask: &Mask,
    references: Option<&ReferenceSamples>,
    cancel: Option<&AtomicBool>,
) -> Option<RenderedMaskCoverage> {
    let head = demosaic::matching(renderer, working, raw, settings, cancel)?;
    let input = ai::manual_input(&head, settings, &renderer.calibration, cancel)?;
    let working = input.as_ref();
    let denoise = if mask.coverage_needs_pixels() {
        blend_cache::global(working, raw, settings, &renderer.calibration, cancel)?
    } else {
        None
    };
    // Verify the profile for geometry-only overlays too. A mask should
    // never be shown over a stale preview after a binding failure.
    let pipeline = DisplayPipeline::new(raw, settings, renderer).ok()?;
    let pre_local = if mask.coverage_needs_pixels() {
        let scene = scene_mapping::Mapping::prepare(
            working,
            raw,
            settings,
            pipeline.short_gains,
            None,
            cancel,
        )?;
        let haze = haze::Pass::prepare(working, raw, settings, &pipeline, cancel)?;
        Some(pre_local_pixels(
            working,
            settings,
            denoise.as_ref(),
            &pipeline,
            scene.as_ref(),
            haze.as_ref(),
        ))
    } else {
        None
    };
    if is_cancelled(cancel) {
        return None;
    }
    let coverage = resolve_mask_coverage(
        mask,
        working,
        raw,
        settings,
        pre_local
            .as_deref()
            .map(|disp| MaskPixels { disp, references }),
    );
    Some(effective(coverage, mask, working))
}

fn effective(mut coverage: Vec<f32>, mask: &Mask, working: &WorkingImage) -> RenderedMaskCoverage {
    let opacity = mask.opacity.clamp(0., 1.);
    for x in &mut coverage {
        *x *= opacity;
    }
    RenderedMaskCoverage {
        width: working.width,
        height: working.height,
        coverage,
    }
}

/// A preview with its selected mask. The optional screen image has
/// the same geometry as the original sRGB image used for sampling.
pub struct MaskPreview {
    pub image: RenderedImage,
    pub screen: Option<RenderedImage>,
    pub coverage: RenderedMaskCoverage,
}

/// Render a selected mask alongside a cached whole photo. The index must
/// refer to the supplied settings. Cancellation discards every output.
pub fn render_mask_preview(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    index: usize,
    convert: Option<&OutputTransform<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<MaskPreview>> {
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let mask = settings
        .masks
        .get(index)
        .ok_or_else(|| CoreError::Decode("The selected mask is unavailable.".into()))?;
    if head.origin != (0., 0.) || (head.width, head.height) != head.full_dims {
        return Err(CoreError::Decode(
            "A whole preview needs the entire cached image.".into(),
        ));
    }
    if needs_separate(head, settings, mask) {
        return separate(renderer, head, raw, settings, mask, convert, cancel);
    }
    let Some(planes) = planes(renderer, head, raw, settings, index, convert, None, cancel)? else {
        return Ok(None);
    };
    let geometry = |img| apply_geometry(img, raw.metadata.orientation, settings);
    let image = geometry(planes.image);
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let screen = planes.screen.map(geometry);
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let coverage = apply_mask_geometry(planes.coverage, raw.metadata.orientation, settings);
    Ok((!is_cancelled(cancel)).then_some(MaskPreview {
        image,
        screen,
        coverage,
    }))
}

pub(super) fn needs_separate(head: &WorkingImage, settings: &DevelopSettings, mask: &Mask) -> bool {
    // Keep the existing allocation schedule on large frames. If only the
    // overlay needs image pixels, avoid keeping an extra float RGB plane
    // through construction of other masks (especially local Noise).
    let extra_pixels = settings.masks.len() > 1
        && mask.coverage_needs_pixels()
        && !settings.masks.iter().any(Mask::needs_pixels);
    extra_pixels || head.width.saturating_mul(head.height) > 8 * 1024 * 1024
}

/// Untrimmed, sensor-aligned planes for a validated mask index.
#[allow(clippy::too_many_arguments)]
pub(super) fn planes(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    index: usize,
    convert: Option<&OutputTransform<'_>>,
    references: Option<&ReferenceSamples>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<MaskPreview>> {
    let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
    let Some(head) = demosaic::matching(renderer, head, raw, settings, cancel) else {
        return Ok(None);
    };
    let Some(input) = ai::manual_input(&head, settings, &renderer.calibration, cancel) else {
        return Ok(None);
    };
    let Some(prepared) = Prepared::new(
        &input,
        raw,
        settings,
        &pipeline,
        Some(index),
        references,
        cancel,
    ) else {
        return Ok(None);
    };
    let mut original = convert.map(|_| RenderedImage {
        width: head.width,
        height: head.height,
        rgba: vec![0; 4 * head.width * head.height],
    });
    let target = output::Target {
        convert,
        original: original.as_mut(),
    };
    let Some(display) =
        render_prepared(&prepared, raw, settings, &pipeline, false, target, cancel)?
    else {
        return Ok(None);
    };
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let Some(values) = prepared.into_coverage() else {
        return Ok(None);
    };
    let (image, screen) = match original {
        Some(image) => (image, Some(display)),
        None => (display, None),
    };
    let coverage = effective(values, &settings.masks[index], &head);
    Ok((!is_cancelled(cancel)).then_some(MaskPreview {
        image,
        screen,
        coverage,
    }))
}

fn separate(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    mask: &Mask,
    convert: Option<&OutputTransform<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<MaskPreview>> {
    let (image, screen) = if let Some(transform) = convert {
        let Some((image, screen)) =
            render_preview_pair(renderer, head, raw, settings, None, transform, cancel)?
        else {
            return Ok(None);
        };
        (image, Some(screen))
    } else {
        let Some(image) = renderer.render_working_checked(head, raw, settings, cancel)? else {
            return Ok(None);
        };
        (image, None)
    };
    Ok(renderer
        .render_mask_coverage(head, raw, settings, mask, cancel)
        .filter(|_| !is_cancelled(cancel))
        .map(|coverage| MaskPreview {
            image,
            screen,
            coverage,
        }))
}

#[cfg(test)]
#[path = "mask_preview_tests.rs"]
mod tests;
