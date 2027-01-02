//! Shared pre-local color sampling and pixel-dependent mask coverage.
use super::*;

pub(super) fn coverage_frame(
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
) -> CoverageFrame {
    let orientation = raw.metadata.orientation.then(
        settings
            .orientation
            .unwrap_or(crate::metadata::Orientation::Normal),
    );
    CoverageFrame {
        full_w: working.full_dims.0,
        full_h: working.full_dims.1,
        origin: working.origin,
        buf_w: working.width,
        buf_h: working.height,
        orientation,
        crop: settings.crop.unwrap_or_default(),
        space: FrameSpace::Working,
        smooth_gradient: crate::mask::smooth_gradient(settings),
    }
}

pub(super) fn resolve_mask_coverage(
    mask: &Mask,
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    pre_local: Option<MaskPixels<'_>>,
) -> Vec<f32> {
    let frame = coverage_frame(working, raw, settings);
    match pre_local {
        Some(pixels) if mask.coverage_needs_pixels() => {
            rasterize_with_references(mask, &frame, Some(pixels), |i, component| {
                component
                    .range
                    .map_or(1.0, |range| range.weight(pixels.disp[i]))
            })
        }
        _ => rasterize_coverage(mask, &frame),
    }
}

pub(super) fn pre_local_pixels(
    working: &WorkingImage,
    settings: &DevelopSettings,
    denoise: Option<&ManualNr<'_>>,
    pipeline: &DisplayPipeline<'_>,
    scene: Option<&scene_mapping::Mapping>,
    haze: Option<&haze::Pass>,
) -> Vec<[f32; 3]> {
    (0..working.width * working.height)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % working.width, i / working.width);
            pre_local_pixel(working, (x, y), settings, denoise, pipeline, scene, haze)
        })
        .collect()
}

pub(super) fn pre_local_pixel(
    working: &WorkingImage,
    (x, y): (usize, usize),
    settings: &DevelopSettings,
    denoise: Option<&ManualNr<'_>>,
    pipeline: &DisplayPipeline<'_>,
    scene: Option<&scene_mapping::Mapping>,
    haze: Option<&haze::Pass>,
) -> [f32; 3] {
    let cam = match denoise {
        Some(pass) => denoised_camera_pixel(working, pass, x, y),
        None => ai_camera_pixel(working, settings, x, y),
    };
    let sample = haze.map(|h| h.sample(x, y, 0.));
    if pipeline.working_space == color::WorkingSpace::LinearProPhoto {
        pipeline.wide_pixel(working, (x, y), cam, scene, sample, &[])
    } else {
        pipeline.apply(x, y, cam, scene, sample)
    }
}
