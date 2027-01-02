//! Native zoom windows in the final photo's pixel coordinates.
//! A window is view state. It never changes the edit or the mask anchors.

use super::*;

mod cache;
mod mask;
mod reduced;
use crate::{
    develop::MaskGeometry,
    geometry::{self, CropSampler},
    metadata::Orientation,
};
pub use cache::NativeHeadCache;
pub use mask::render_mask_checked;
pub use reduced::{render_reduced, supports_reduced};

/// (x, y, width, height), in pixels with an inclusive origin.
pub type Window = (usize, usize, usize, usize);

struct Frame {
    orientation: Orientation,
    width: usize,
    height: usize,
    crop: Option<CropSampler>,
}

impl Frame {
    fn new(raw: &DecodedRaw, s: &DevelopSettings) -> Self {
        let (_, _, w, h) = roi(raw);
        let orientation = raw
            .metadata
            .orientation
            .then(s.orientation.unwrap_or(Orientation::Normal));
        let (width, height) = if orientation.swaps_dimensions() {
            (h, w)
        } else {
            (w, h)
        };
        let crop = s
            .crop
            .as_ref()
            .filter(|c| !c.is_full_frame())
            .map(|c| CropSampler::new(width, height, c));
        Self {
            orientation,
            width,
            height,
            crop,
        }
    }

    fn size(&self) -> (usize, usize) {
        self.crop
            .as_ref()
            .map_or((self.width, self.height), |c| c.size)
    }

    /// Smallest oriented buffer that includes every bilinear neighbor.
    /// The inverse transform is affine, hence its extrema are at corners.
    fn bounds(&self, window: Window) -> Option<Window> {
        let (x, y, w, h) = window;
        let (width, height) = self.size();
        if w == 0 || h == 0 || x.checked_add(w)? > width || y.checked_add(h)? > height {
            return None;
        }
        let Some(crop) = &self.crop else {
            return Some(window);
        };
        let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
        for i in [x, x + w - 1] {
            for j in [y, y + h - 1] {
                let (fx, fy) = crop.source(i, j);
                if !fx.is_finite() || !fy.is_finite() {
                    return None;
                }
                // Match geometry::sample_bilinear: clamp the base pixel,
                // then read its right and lower neighbors where available.
                let x = (fx.floor() as usize).min(self.width - 1);
                let y = (fy.floor() as usize).min(self.height - 1);
                left = left.min(x);
                top = top.min(y);
                right = right.max((x + 2).min(self.width));
                bottom = bottom.max((y + 2).min(self.height));
            }
        }
        Some((left, top, right - left, bottom - top))
    }

    fn sensor(&self, (mut x, mut y, w, h): Window) -> RenderParams {
        let (transpose, flip_x, flip_y) = self.orientation.decompose();
        if flip_x {
            x = self.width - x - w;
        }
        if flip_y {
            y = self.height - y - h;
        }
        if transpose {
            RenderParams::for_region(y, x, h, w)
        } else {
            RenderParams::for_region(x, y, w, h)
        }
    }

    fn finish(
        &self,
        image: RenderedImage,
        window: Window,
        bounds: Window,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedImage> {
        let image = if self.orientation == Orientation::Normal {
            image
        } else {
            let (rgba, width, height) = geometry::apply_orientation(
                &image.rgba,
                image.width,
                image.height,
                self.orientation,
            );
            RenderedImage {
                rgba,
                width,
                height,
            }
        };
        if is_cancelled(cancel) {
            return None;
        }
        let Some(crop) = &self.crop else {
            return Some(image);
        };
        let (x, y, width, height) = window;
        let mut rgba = vec![0; width * height * 4];
        rgba.par_chunks_mut(width * 4)
            .enumerate()
            .try_for_each(|(j, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (i, p) in row.chunks_exact_mut(4).enumerate() {
                    let (fx, fy) = crop.source(x + i, y + j);
                    p.copy_from_slice(&geometry::sample_bilinear(
                        &image.rgba,
                        image.width,
                        image.height,
                        fx - bounds.0 as f32,
                        fy - bounds.1 as f32,
                    ));
                }
                Some(())
            })?;
        Some(RenderedImage {
            rgba,
            width,
            height,
        })
    }
}

/// True size after EXIF, user orientation and crop. Unlike multiplying a
/// proxy size by its downsample, this preserves partial blocks at the edges.
pub fn full_size(raw: &DecodedRaw, settings: &DevelopSettings) -> (usize, usize) {
    Frame::new(raw, settings).size()
}

struct Plan {
    frame: Frame,
    bounds: Window,
    params: RenderParams,
    trim: Option<Window>,
}

/// Check eligibility before queuing a pan. AI plates require whole heads.
/// Auto Mask samples stamp centers potentially far outside the visible area.
pub fn supports(settings: &DevelopSettings) -> bool {
    if settings.ai_denoise.requested() {
        return false;
    }
    if let Some(crop) = &settings.crop {
        if ![crop.x, crop.y, crop.angle].iter().all(|n| n.is_finite())
            || ![crop.width, crop.height].iter().all(|&n| n > 0. && n <= 1.)
        {
            return false;
        }
    }
    !settings
        .masks
        .iter()
        .flat_map(|mask| &mask.components)
        .any(|component| {
            matches!(
                &component.geometry,
                MaskGeometry::Brush { strokes } if strokes.iter().any(|stroke| stroke.auto_mask)
            )
        })
}

fn plan(raw: &DecodedRaw, settings: &DevelopSettings, window: Window) -> Option<Plan> {
    if !supports(settings) || raw.width == 0 || raw.height == 0 {
        return None;
    }
    let frame = Frame::new(raw, settings);
    let bounds = frame.bounds(window)?;
    let (mut params, trim) = padded_region(raw, settings, &frame.sensor(bounds));
    let (_, _, w, h) = roi(raw);
    let (x, y, rw, rh) = params.region?;
    params.region = Some(clamp_region(w, h, x, y, rw, rh));
    Some(Plan {
        frame,
        bounds,
        params,
        trim,
    })
}

/// Return the padded, pre-orientation head to cache for a native photo
/// window. Key by source identity and the complete returned parameters.
/// Use the existing whole-frame path for invalid windows, AI, Auto Mask,
/// or when a separate mask or sharpening overlay is required.
pub fn params(
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Window,
) -> Option<RenderParams> {
    Some(plan(raw, settings, window)?.params)
}

/// Render a cached head built from [params] with this RAW and renderer.
/// Use [CpuRenderer::working_image_for_settings] and [WorkingImage::matches_demosaic]
/// to avoid rebuilding the requested reconstruction after edits.
/// A cancelled render returns Ok(None). A mismatched or unsupported head
/// is an error. The histogram of this patch does not represent the photo.
pub fn render_checked(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Window,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    render_checked_with_output(renderer, head, raw, settings, window, None, cancel)
}

/// Like [render_checked], with the same pre-quantization output transform
/// as [CpuRenderer::render_working_with_output]. Geometry follows conversion.
pub fn render_checked_with_output(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Window,
    output: Option<&OutputTransform<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let plan = checked_plan(head, raw, settings, window)?;
    let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
    let Some(head) = demosaic::matching(renderer, head, raw, settings, cancel) else {
        return Ok(None);
    };
    let Some(image) = develop_display(
        &head,
        raw,
        settings,
        &pipeline,
        false,
        output::Target::single(output),
        cancel,
    )?
    else {
        return Ok(None);
    };
    Ok(plan.finish(image, window, cancel))
}

fn checked_plan(
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    window: Window,
) -> Result<Plan> {
    let plan = plan(raw, settings, window)
        .ok_or_else(|| CoreError::Decode("This preview needs the whole photo.".into()))?;
    let (_, _, w, h) = roi(raw);
    if head.downsample != 1
        || head.full_dims != (w, h)
        || head.ai_plate.is_some()
        || Some((
            head.origin.0 as usize,
            head.origin.1 as usize,
            head.width,
            head.height,
        )) != plan.params.region
    {
        return Err(CoreError::Decode(
            "The cached preview does not match the requested area.".into(),
        ));
    }
    Ok(plan)
}

impl Plan {
    fn finish(
        &self,
        mut image: RenderedImage,
        window: Window,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedImage> {
        if let Some((x, y, w, h)) = self.trim {
            image = crop_rendered(image, x, y, w, h);
        }
        self.frame.finish(image, window, self.bounds, cancel)
    }
}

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
    let Some(display) = develop_display(&head, raw, settings, &pipeline, false, target, cancel)?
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

pub(super) fn needs_separate_passes(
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
