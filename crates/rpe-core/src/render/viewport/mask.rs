//! Native photo and effective mask coverage in the same output rectangle.
use super::*;

/// Use a head built from [params] for the requested window and pass the
/// selected mask's index in the same settings. Cancellation drops all planes.
/// Like [render_checked], this rejects AI plates.
pub fn render_mask_checked(
    renderer: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    (window, index): (Window, usize),
    convert: Option<&OutputTransform<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<MaskPreview>> {
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let plan = checked_plan(head, raw, settings, window)?;
    let mask = settings
        .masks
        .get(index)
        .ok_or_else(|| CoreError::Decode("The selected mask is unavailable.".into()))?;
    let Some(head) = demosaic::matching(renderer, head, raw, settings, cancel) else {
        return Ok(None);
    };
    let head = head.as_ref();
    let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
    let Some(references) = head.auto_mask_references.resolve(
        renderer,
        head,
        raw,
        settings,
        &pipeline,
        Some(index),
        cancel,
    )?
    else {
        return Ok(None);
    };
    let (image, screen, values) = if mask_preview::needs_separate(head, settings, mask) {
        let (image, screen) = if let Some(f) = convert {
            let Some((image, screen)) =
                render_preview_pair(renderer, head, raw, settings, Some(window), f, cancel)?
            else {
                return Ok(None);
            };
            (image, Some(screen))
        } else {
            let Some(image) = render_checked(renderer, head, raw, settings, window, cancel)? else {
                return Ok(None);
            };
            (image, None)
        };
        let Some(values) = mask_preview::coverage(
            renderer,
            head,
            raw,
            settings,
            mask,
            Some(&references),
            cancel,
        ) else {
            return Ok(None);
        };
        (image, screen, values)
    } else {
        let Some(planes) = mask_preview::planes(
            renderer,
            head,
            raw,
            settings,
            index,
            convert,
            Some(&references),
            cancel,
        )?
        else {
            return Ok(None);
        };
        let Some(image) = plan.finish(planes.image, window, cancel) else {
            return Ok(None);
        };
        let screen = match planes.screen {
            Some(display) if !is_cancelled(cancel) => {
                let Some(display) = plan.finish(display, window, cancel) else {
                    return Ok(None);
                };
                Some(display)
            }
            Some(_) => return Ok(None),
            None => None,
        };
        (image, screen, planes.coverage)
    };
    Ok(plan
        .coverage(values, window, cancel)
        .map(|coverage| MaskPreview {
            image,
            screen,
            coverage,
        }))
}

impl Plan {
    fn coverage(
        &self,
        mut plane: RenderedMaskCoverage,
        (x, y, width, height): Window,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedMaskCoverage> {
        if is_cancelled(cancel) {
            return None;
        }
        // Trim the processing support in sensor coordinates. Moving rows
        // toward the front avoids retaining a second padded plane.
        if let Some((left, top, w, h)) = self.trim {
            for j in 0..h {
                let start = (top + j) * plane.width + left;
                plane.coverage.copy_within(start..start + w, j * w);
            }
            plane.coverage.truncate(w * h);
            plane.width = w;
            plane.height = h;
        }
        if self.frame.orientation != Orientation::Normal {
            (plane.coverage, plane.width, plane.height) = geometry::apply_orientation_scalar(
                &plane.coverage,
                plane.width,
                plane.height,
                self.frame.orientation,
            );
        }
        if is_cancelled(cancel) {
            return None;
        }
        let Some(crop) = &self.frame.crop else {
            return Some(plane);
        };
        let mut coverage = vec![0.; width * height];
        coverage
            .par_chunks_mut(width)
            .enumerate()
            .try_for_each(|(j, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (i, value) in row.iter_mut().enumerate() {
                    // Use the full frame's pixel centers and the exact same
                    // interpolation as apply_crop_straighten_scalar.
                    let (fx, fy) = crop.source(x + i, y + j);
                    *value = geometry::sample_bilinear_scalar(
                        &plane.coverage,
                        plane.width,
                        plane.height,
                        fx - self.bounds.0 as f32,
                        fy - self.bounds.1 as f32,
                    );
                }
                Some(())
            })?;
        (!is_cancelled(cancel)).then_some(RenderedMaskCoverage {
            width,
            height,
            coverage,
        })
    }
}
