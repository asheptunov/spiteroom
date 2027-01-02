use super::*;

/// Offline 1:1 comparison for #480. Change only the chroma guidance, keeping
/// V1 luminance filtering, sharpening, color and geometry fixed. This function
/// never modifies the cached head. Use a padded window when measuring edges
/// with sharpening enabled.
pub fn render_chroma_working(
    renderer: &CpuRenderer,
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
) -> Result<RenderedImage> {
    if settings.ai_denoise.enabled || settings.color_nr == 0. {
        return renderer
            .render_working_checked(working, raw, settings, None)?
            .ok_or_else(|| CoreError::Decode("Unable to develop cached head".into()));
    }
    let planes = working.denoise.as_ref().ok_or_else(|| {
        CoreError::Decode("The chroma comparison requires a native-resolution working image".into())
    })?;
    let pass = denoise::DenoiseApply::prepare(
        planes,
        settings.color_nr,
        settings.luma_nr,
        &renderer.calibration,
        None,
    )
    .expect("uncancelled filter")
    .protect_color_edges(raw.metadata.iso);
    let (x0, y0) = (working.origin.0 as usize, working.origin.1 as usize);
    let mut filtered = WorkingImage {
        cam: working.cam.clone(),
        preview_filter: Default::default(),
        denoise: None,
        ai_plate: None,
        auto_mask_references: Default::default(),
        highlight_cache: working.highlight_cache.clone(),
        haze_cache: Default::default(),
        ..*working
    };
    filtered
        .cam
        .par_chunks_mut(working.width)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = pass.apply_relative(x0 + x, y0 + y, *pixel);
            }
        });
    Ok(renderer
        .render_working_checked(&filtered, raw, settings, None)?
        .expect("uncancelled render"))
}
