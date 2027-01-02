//! Offline, explicit comparison path for #490. It never selects a process for
//! saved edits or alters the shared, settings-free preview cache.

use super::*;
use crate::denoise::{DenoiseApply, DenoisePlanes};

pub(super) mod dct;

fn validate(ds: usize, s: &DevelopSettings) -> Result<()> {
    if ds != 1 || s.ai_denoise.enabled || !s.masks.is_empty() {
        return Err(CoreError::Decode(
            "The luminance experiment requires a 1:1 render with AI denoise off and no masks"
                .into(),
        ));
    }
    Ok(())
}

/// Render a full frame or region with experimental manual luminance filtering.
/// Use only for comparisons at 1:1 with AI denoise disabled and no masks.
/// Zero Luminance uses the regular renderer.
pub fn render_luma_candidate(
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    params: &RenderParams,
) -> Result<RenderOutput> {
    validate(params.downsample, settings)?;
    if denoise::effective_luma_amount(settings.luma_nr) == 0.0 {
        return renderer.render(raw, settings, params);
    }

    let mut padded = *params;
    let trim = params.region.map(|(x, y, w, h)| {
        let (_, _, width, height) = roi(raw);
        let (x, y, w, h) = clamp_region(width, height, x, y, w, h);
        let pad = dct::SUPPORT + spatial_support(raw, settings, 1);
        let (dx, dy) = (x.min(pad), y.min(pad));
        padded.region = Some((x - dx, y - dy, w + dx + pad, h + dy + pad));
        (dx, dy, w.max(1), h.max(1))
    });
    let mut working = renderer
        .working_image_for_settings(raw, &padded, settings, None)
        .expect("uncancelled render");
    let planes = working.denoise.take().expect("1:1 head");
    filter(&mut working, &planes, settings, &renderer.calibration, raw);
    drop(planes);
    let pipeline = DisplayPipeline::new(raw, settings, renderer)?;
    let image = develop_working(&working, raw, settings, &pipeline, trim, None, None)?
        .expect("uncancelled render");
    let mut plan = build_plan(settings, &renderer.calibration);
    if let Some(step) = plan
        .steps
        .iter_mut()
        .find(|s| s.stage == RenderStage::NoiseReduction)
    {
        step.note.push_str(", experimental block DCT luminance");
    }
    Ok(RenderOutput {
        image,
        plan,
        histogram: Histogram::from_samples(
            &raw.samples,
            raw.metadata.white_level,
            renderer.histogram_bins,
        ),
    })
}

/// Like [render_luma_candidate] for a shared 1:1 working image of the same RAW.
/// Returns the whole supplied window. Reserve fifteen sensor pixels for
/// edge-aware X-Trans and seven otherwise. Include that much interior
/// padding on each side, plus any sharpening support. For automatically
/// padded, trimmed regional output, use the one-shot function above.
pub fn render_luma_working(
    renderer: &CpuRenderer,
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
) -> Result<RenderedImage> {
    validate(working.downsample, settings)?;
    if denoise::effective_luma_amount(settings.luma_nr) == 0.0 {
        return Ok(renderer
            .render_working_checked(working, raw, settings, None)?
            .expect("uncancelled render"));
    }
    // Match the head before baking the filter. A late replacement would
    // discard the filtered samples when switching reconstruction.
    let head =
        demosaic::matching(renderer, working, raw, settings, None).expect("uncancelled render");
    let working = head.as_ref();
    let planes = working.denoise.as_ref().expect("1:1 head");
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
    filter(&mut filtered, planes, settings, &renderer.calibration, raw);
    Ok(renderer
        .render_working_checked(&filtered, raw, settings, None)?
        .expect("uncancelled render"))
}

// Bake Color once into the private camera buffer. No denoise planes are attached
// when the usual display, sharpening and geometry stages consume that buffer.
fn filter(
    work: &mut WorkingImage,
    planes: &DenoisePlanes,
    settings: &DevelopSettings,
    calibration: &Calibration,
    raw: &DecodedRaw,
) {
    let color = DenoiseApply::prepare(planes, settings.color_nr, 0.0, calibration, None)
        .expect("uncancelled color pass");
    let (x0, y0) = (work.origin.0 as usize, work.origin.1 as usize);
    let width = work.width;
    work.cam
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = color.apply_relative(x0 + x, y0 + y, *pixel);
            }
        });
    drop(color);
    let spectrum = dct::Spectrum::new(work, raw, settings.process_version);
    let [red, blue] = planes.neutral_gains();
    let y: Vec<f32> = work
        .cam
        .par_iter()
        .map(|p| (red * p[0] + 2.0 * p[1] + blue * p[2]) * 0.25)
        .collect();
    let removed = dct::correction(
        &y,
        width,
        (x0, y0),
        manual::Luminance::new(settings, None),
        spectrum,
        Some(planes.noise_model()),
        None,
    )
    .expect("uncancelled comparison");
    work.cam.par_iter_mut().zip(removed).for_each(|(p, d)| {
        p[0] = (p[0] - d / red).max(0.0);
        p[1] = (p[1] - d).max(0.0);
        p[2] = (p[2] - d / blue).max(0.0);
    });
}
