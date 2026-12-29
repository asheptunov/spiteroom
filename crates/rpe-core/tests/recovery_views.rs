//! Exercise #514 on the same settings-free heads used while editing and panning.
use rpe_core::{
    color, render::viewport, test_support::XTRANS, AdaptiveToneVersion as Rev, CpuRenderer,
    DecodedRaw, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams, RenderedImage,
};
use std::sync::{atomic::AtomicBool, Arc};

// A lamp with a clipped green core, a shoulder with changing red and blue
// measurements, and an intact rim. The core is not white after WB, so the
// optional neutral-only correction and the color estimate have distinct targets.
fn lamp(cfa: &str, center: usize) -> DecodedRaw {
    let (width, height) = (center + 72, 144);
    let n = if cfa == XTRANS { 6 } else { 2 };
    let metadata = serde_json::from_value(serde_json::json!({
        "make": "Synthetic", "model": "Lamp", "iso": 100, "orientation": "Normal",
        "width": width, "height": height, "cfa_pattern": cfa, "bits_per_sample": 14,
        "white_level": 16383, "black_levels": vec![0.; n*n], "wb_coeffs": [2.,1.,2.,1.],
        "color_matrix": color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let radius = x.abs_diff(center).max(y.abs_diff(72)) as f32;
            let light = 1.6 - 0.8 * ((radius - 18.) / 18.).clamp(0., 1.);
            let ratio = match cfa.as_bytes()[y % n * n + x % n] {
                b'R' => 0.5,
                b'G' => 1.,
                _ => 0.375,
            };
            (16383. * (ratio * light).min(1.)).round() as u16
        })
        .collect();
    DecodedRaw {
        metadata,
        width,
        height,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn recovered() -> DevelopSettings {
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    // In V2.2 a mask is stronger, so equal and opposite values differ.
    edit.v2_minor = rpe_core::V2Minor::V2_1;
    edit.set_adaptive_tone(true);
    edit.adaptive_tone_version = Rev::LocalContrastV9;
    edit.set_profile(Profile::Linear);
    edit.exposure = -1.;
    edit.highlights = -100.;
    edit
}

fn everywhere(highlights: f32) -> Mask {
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.highlights = highlights;
    mask
}

// A fresh one-shot render, before the export encoder introduces JPEG loss.
fn fresh(raw: &DecodedRaw, edit: &DevelopSettings, params: &RenderParams) -> RenderedImage {
    CpuRenderer::default()
        .render_with_output(raw, edit, params, None, None)
        .unwrap()
        .image
}

#[test]
fn global_and_local_recovery_agree_in_fit_and_full_export_and_cancel_at_zero() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = lamp(pattern, 72);
        for params in [
            RenderParams::for_max_dim(&raw, 24),
            RenderParams::for_max_dim(&raw, 48),
            RenderParams::full(),
        ] {
            let ds = params.downsample;
            let edit = recovered();
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            let mut fixed = edit.clone();
            assert!(fixed.set_fixed_recovery(true));
            assert_eq!(fixed.adaptive_tone_version, Rev::FixedRecoveryV9);

            let expected = fresh(&raw, &edit, &params);
            let neutral = fresh(&raw, &fixed, &params);
            // Require a visible contribution from the color estimate itself,
            // beyond what an identical Highlights roll-off alone would produce.
            let center = 4 * ((72 / ds) * expected.width + 72 / ds);
            assert!(
                expected.rgba[center + 1] > neutral.rgba[center + 1].saturating_add(3),
                "{pattern} 1/{ds}: color and neutral green {} vs {}",
                expected.rgba[center + 1],
                neutral.rgba[center + 1]
            );
            for (global, reference) in [(&edit, &expected), (&fixed, &neutral)] {
                let baseline = DevelopSettings {
                    highlights: 0.,
                    ..global.clone()
                };
                let local = DevelopSettings {
                    masks: vec![everywhere(-100.)],
                    ..baseline.clone()
                };
                let cancelled = DevelopSettings {
                    masks: vec![everywhere(100.)],
                    ..global.clone()
                };
                let rev = global.adaptive_tone_version;
                assert!(
                    &render(&local) == reference,
                    "{pattern} 1/{ds} {rev:?} local"
                );
                assert!(
                    &render(global) == reference,
                    "{pattern} 1/{ds} {rev:?} global"
                );
                let zero = fresh(&raw, &baseline, &params);
                assert!(&zero != reference, "{pattern} 1/{ds} {rev:?} inactive");
                assert!(
                    render(&cancelled) == zero,
                    "{pattern} 1/{ds} {rev:?} cancellation"
                );
            }
        }
    }
}

fn matches_window(full: &RenderedImage, patch: &RenderedImage, window: viewport::Window) -> bool {
    let (x, y, w, h) = window;
    (patch.width, patch.height) == (w, h)
        && patch
            .rgba
            .chunks_exact(w * 4)
            .enumerate()
            .all(|(row, bytes)| {
                let start = 4 * ((y + row) * full.width + x);
                bytes == &full.rgba[start..start + bytes.len()]
            })
}

#[test]
fn undo_and_redo_on_panned_heads_keep_the_correct_plan_across_a_sensor_tile_boundary() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        // Straddle two 64-cell tiles of the full render. Panned heads have
        // different sensor origins and use a different set of support cells.
        let raw = Arc::new(lamp(pattern, 384));
        let mut current = recovered();
        current.set_edge_demosaic(true);
        current.highlights = -25.;
        let mut mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.76, 0.5],
            end: [0.89, 0.5],
        });
        mask.adjustments.highlights = -75.;
        current.masks.push(mask);
        let mut previous = current.clone();
        previous.adaptive_tone_version = Rev::LocalContrastV8;
        let mut fixed = current.clone();
        assert!(fixed.set_fixed_recovery(true));
        let edits = [previous, current, fixed];
        let exports = edits
            .each_ref()
            .map(|s| fresh(&raw, s, &RenderParams::full()));
        let history = edits.each_ref().map(|s| s.to_json().unwrap());
        let mut cache = viewport::NativeHeadCache::default();
        let stop = AtomicBool::new(true);
        for (window, order) in [
            ((329, 47, 78, 51), [0, 1, 2, 1, 0]),
            ((367, 59, 53, 38), [1, 0, 1, 2, 1]),
        ] {
            let mut changed = false;
            for (step, index) in order.into_iter().enumerate() {
                let edit = DevelopSettings::from_json(&history[index]).unwrap();
                let params = viewport::params(&raw, &edit, window).unwrap();
                if step != 0 {
                    assert!(
                        cache.matches(&cpu, &raw, &params, &edit),
                        "revision invalidated the camera head"
                    );
                }
                let head = cache.prepare(&cpu, &raw, &params, &edit, None).unwrap();
                if index == 1 {
                    assert!(
                        viewport::render_checked(&cpu, head, &raw, &edit, window, Some(&stop))
                            .unwrap()
                            .is_none()
                    );
                }
                let patch = viewport::render_checked(&cpu, head, &raw, &edit, window, None)
                    .unwrap()
                    .unwrap();
                assert!(
                    matches_window(&exports[index], &patch, window),
                    "{pattern} {window:?} {:?}",
                    edit.adaptive_tone_version
                );
                if index == 1 {
                    changed |= !matches_window(&exports[0], &patch, window);
                }
            }
            assert!(
                changed,
                "{pattern} {window:?} did not exercise the V9 change"
            );
        }
    }
}
