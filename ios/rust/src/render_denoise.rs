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

const MISSING: &str = "AI denoise result unavailable. Open this photo on desktop.";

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

#[test]
fn fit_uses_transferred_plate_and_rejects_missing_or_corrupt_results() {
    use rpe_core::{color, AiPlate};
    let (width, height) = (144, 96);
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Denoise","orientation":"Normal","width":width,"height":height,
        "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let raw = DecodedRaw {
        width,
        height,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        samples: (0..width * height).map(|i| (i % 16000) as u16).collect(),
    };
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("photo.raw");
    std::fs::write(&original, b"original").unwrap();
    let catalog = directory.path().join("Library.rpedb");
    let source = Source {
        original: &original,
        catalog: Some(&catalog),
        frame: 2,
    };
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.ai_denoise.enabled = true;
    settings.ai_denoise.amount = 100.;
    let renderer = CpuRenderer::default();
    let mut fit = BoundedPreview::new(72, 72 * 72).unwrap();
    let cancel = AtomicBool::default();
    assert!(
        matches!(prepare(&source,&mut fit,&renderer,&raw,&settings,&cancel), Err(error) if error == MISSING)
    );
    let hash = hash_file_until(&original, || false).unwrap();
    let identity = attachment::Identity::for_settings(&hash, 2, &settings);
    let path = attachment::path(&catalog, identity).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let plate = AiPlate::new(width, height, vec![[4000, 5000, 6000]; width * height]).unwrap();
    let mut bytes = vec![];
    attachment::write(&mut bytes, identity, &plate).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let head = prepare(&source, &mut fit, &renderer, &raw, &settings, &cancel).unwrap();
    let actual = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    let mut expected = fit.prepare(&renderer, &raw, &settings, None).unwrap();
    let (w, h) = expected.dimensions();
    assert!(expected.set_ai_plate(
        &renderer,
        AiPlate::new(w, h, vec![[4000, 5000, 6000]; w * h]).unwrap()
    ));
    let expected = fit
        .render(&renderer, &expected, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_eq!(actual.rgba, expected.rgba);
    // The worker rejects unsupported AI export before releasing the fit head.
    let worker = super::RenderWorker {
        mailbox: std::sync::Arc::default(),
        thread: None,
    };
    let job = worker.start_export(settings.clone(), "photo.raw".into(), 100);
    assert!(
        matches!(job.poll(), Some(Err(error)) if error == super::export::AI_EXPORT_UNAVAILABLE)
    );
    assert!(worker.mailbox.queue.lock().unwrap().export.is_none());
    settings.exposure = 0.5;
    let edited = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_ne!(edited.rgba, actual.rgba);

    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(
        matches!(prepare(&source,&mut fit,&renderer,&raw,&settings,&cancel), Err(error) if error == MISSING)
    );
    settings.ai_denoise.amount = 0.;
    assert!(prepare(&source, &mut fit, &renderer, &raw, &settings, &cancel).is_ok());
}
