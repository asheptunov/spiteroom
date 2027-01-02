//! Fit preview reuse only. A missing result must never produce ordinary RAW pixels.
use rpe_catalog::{denoise_attachment as attachment, import::hash_file_until};
use rpe_core::{
    render::{
        bounded_preview::{BoundedPreview, PreviewHead},
        camera_dimensions,
    },
    CpuRenderer, DecodedRaw, DevelopSettings,
};
use std::{
    fs::File,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const MISSING: &str = "AI denoise result unavailable. Open the photo on desktop and transfer its denoise result to this library.";

pub(super) struct Source<'a> {
    pub original: &'a Path,
    pub catalog: Option<&'a Path>,
    pub frame: u32,
}

pub(super) fn identity_changed(a: &DevelopSettings, b: &DevelopSettings) -> bool {
    a.ai_denoise.requested() != b.ai_denoise.requested()
        || (b.ai_denoise.requested()
            && (a.ai_denoise.detailed_input() != b.ai_denoise.detailed_input()
                || a.dng_lens_correction != b.dng_lens_correction
                || a.process_version != b.process_version))
}

pub(super) fn prepare(
    source: &Source<'_>,
    fit: &mut BoundedPreview,
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: &AtomicBool,
) -> Result<PreviewHead, String> {
    let mut head = fit
        .prepare(renderer, raw, settings, Some(cancel))
        .ok_or("Could not construct the sensor preview")?;
    if !settings.ai_denoise.requested() {
        return Ok(head);
    }
    let catalog = source.catalog.ok_or(MISSING)?;
    let hash =
        hash_file_until(source.original, || cancel.load(Ordering::Relaxed)).map_err(|_| MISSING)?;
    let identity = attachment::Identity::for_settings(&hash, source.frame, settings);
    let path = attachment::path(catalog, identity).ok_or(MISSING)?;
    let mut file = File::open(path).map_err(|_| MISSING)?;
    let (w, h) = head.dimensions();
    let plate = attachment::read(
        &mut file,
        identity,
        camera_dimensions(raw),
        fit.params(raw).downsample,
        w * h,
        Some(cancel),
    )
    .map_err(|_| MISSING)?;
    if !head.set_ai_plate(renderer, plate) {
        return Err(MISSING.into());
    }
    Ok(head)
}
