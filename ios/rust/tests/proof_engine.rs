//! Generated RGB output profiles and mosaic exercise the same bounded proof
//! path in host and iPad simulator builds. No external photo or ICC file.
use rpe_core::{
    raw::decode_editable,
    render::{bounded_preview::BoundedPreview, viewport, OutputTransform},
    CpuRenderer, DevelopSettings, RenderParams,
};
use rpe_icc::{Intent, Profile, Transform};
use std::sync::Arc;

#[path = "support/proof.rs"]
mod proof;

#[test]
fn bounded_proof_matches_original_and_native_reduced_output() {
    let directory = tempfile::tempdir().unwrap();
    let path = proof::write_photo(directory.path());
    let raw = Arc::new(decode_editable(&path, 0).unwrap());
    let renderer = CpuRenderer::default();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let profile = Profile::from_bytes(&proof::narrow_profile()).unwrap();
    let transform = Transform::proof(&profile, None, Intent::RelativeColorimetric).unwrap();
    let convert = |src: &[f32], dst: &mut [f32]| {
        transform
            .apply(src, dst)
            .map_err(|e| rpe_core::CoreError::OutputColor(e.to_string()))
    };
    let output: &OutputTransform<'_> = &convert;
    let mut fit = BoundedPreview::new(100, 2000).unwrap();
    let params = fit.params(&raw);
    let head = fit.prepare(&renderer, &raw, &settings, None).unwrap();
    let (original, simulated) = fit
        .render_pair(&renderer, &head, &raw, &settings, output, None)
        .unwrap()
        .unwrap();
    let srgb = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    let direct = renderer
        .render_with_output(&raw, &settings, &params, None, Some(output))
        .unwrap()
        .image;
    assert_eq!(original, srgb);
    assert_eq!(simulated, direct);
    assert_ne!(simulated.rgba, srgb.rgba);
    assert!(simulated.width * simulated.height <= 2000);

    let mut cache = viewport::NativeHeadCache::progressive_preview();
    let window = (32, 16, 64, 48);
    let params = viewport::params(&raw, &settings, window).unwrap();
    let head = cache
        .prepare(&renderer, &raw, &params, &settings, None)
        .unwrap();
    let native = viewport::render_checked_with_output(
        &renderer,
        head,
        &raw,
        &settings,
        window,
        Some(output),
        None,
    )
    .unwrap()
    .unwrap();
    let reduced = cache
        .render_reduced_with_output(&renderer, &raw, &settings, (window, 2), Some(output), None)
        .unwrap()
        .unwrap();
    for (actual, scale) in [(native, 1), (reduced, 2)] {
        let full = renderer
            .render_with_output(
                &raw,
                &settings,
                &RenderParams {
                    downsample: scale,
                    region: None,
                },
                None,
                Some(output),
            )
            .unwrap()
            .image;
        let (x, y, width, height) = window;
        let expected: Vec<_> = (y..y + height)
            .flat_map(|row| {
                let first = (row * full.width + x) * 4;
                full.rgba[first..first + width * 4].iter().copied()
            })
            .collect();
        assert_eq!(actual.rgba, expected);
    }
}
