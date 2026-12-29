//! A small translation must not change the shadow lift on repeated detail.
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, render::viewport, test_support::XTRANS, AdaptiveToneVersion as Rev, CpuRenderer,
    DecodedRaw, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams, RenderedImage,
    Renderer,
};

fn frame(cfa: &str, height: usize, value: impl Fn(usize, usize) -> u16) -> DecodedRaw {
    let width = 6144;
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Guide","orientation":"Normal","width":width,"height":height,
        "cfa_pattern":cfa,"bits_per_sample":14,"white_level":16383,
        "black_levels":vec![0.;cfa.len()],"wb_coeffs":[1,1,1,1],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width,
        height,
        metadata,
        samples: (0..width * height)
            .map(|i| value(i % width, i / width))
            .collect(),
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn adaptive() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    assert!(plain_v2(&mut s));
    // V2.2 has its own model, tested in `scene_balance/tests.rs`.
    s.v2_minor = rpe_core::V2Minor::V2_1;
    s.set_profile(Profile::Linear);
    s.set_adaptive_tone(true);
    assert_eq!(s.adaptive_tone_version, Rev::LocalContrastV13);
    s.color_nr = 0.;
    s.luma_nr = 0.;
    s.sharpen.amount = 0.;
    s.shadows = 100.;
    s
}

fn assert_strong_diagonal_edges_keep_tone(direction: i32) {
    let cpu = CpuRenderer::default();
    let mut raw = frame(XTRANS, 96, |x, y| {
        let offset = x as i32 / 96 % 16 - 8;
        let distance = x as i32 % 96 - 36 + direction * (y as i32 - 36) - offset;
        if distance >= 0 {
            8192
        } else {
            128
        }
    });
    // Vary each intersection independently and compare the central
    // field cell, away from the joins between the 96-pixel wedges.
    for ox in 0..6 {
        for oy in 0..6 {
            raw.metadata.cfa_pattern = (0..36)
                .map(|i| XTRANS.as_bytes()[(i / 6 + oy) % 6 * 6 + (i % 6 + ox) % 6] as char)
                .collect();
            let mut s = adaptive();
            // Isolate the V12 guide from later changes to shadow lift.
            s.adaptive_tone_version = Rev::LocalContrastV12;
            s.exposure = 2.5;
            let p = RenderParams::for_region(0, 24, 16 * 96, 24);
            let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
            let mut old = s.clone();
            old.adaptive_tone_version = Rev::LocalContrastV11;
            let render = |e: &DevelopSettings| cpu.render_working(&head, &raw, e, None).unwrap();
            let before = render(&old);
            let after = render(&s);
            for (a, b) in before
                .rgba
                .chunks_exact(4 * 96)
                .zip(after.rgba.chunks_exact(4 * 96))
            {
                assert_eq!(
                    &a[4 * 24..4 * 48],
                    &b[4 * 24..4 * 48],
                    "{ox} {oy} {direction}"
                );
            }
        }
    }
}

#[test]
fn strong_diagonal_edges_keep_the_original_tone_at_every_xtrans_phase_neg() {
    assert_strong_diagonal_edges_keep_tone(-1);
}

#[test]
fn strong_diagonal_edges_keep_the_original_tone_at_every_xtrans_phase_pos() {
    assert_strong_diagonal_edges_keep_tone(1);
}

fn stripes(cfa: &str, shift: usize) -> DecodedRaw {
    frame(cfa, 240, |x, y| {
        if y < 48 {
            128
        } else if y >= 192 {
            8192
        } else {
            match (x + 24 - shift) % 24 {
                6..=9 => 499,
                10..=13 => 262,
                _ => 362,
            }
        }
    })
}

fn red(out: &RenderedImage, x: usize, y: usize) -> u8 {
    out.rgba[4 * (out.width * y + x)]
}

#[test]
fn translation_preserves_the_patch_and_replaying_an_edit_restores_its_previous_gain() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        for fixed in [false, true] {
            let probe = |shift| {
                let raw = stripes(cfa, shift);
                let mut current = adaptive();
                assert!(current.set_fixed_recovery(fixed));
                let mut old = current.clone();
                old.adaptive_tone_version = Rev::LocalContrastV11;
                assert!(old.set_fixed_recovery(fixed));
                let mut saved = DevelopSettings::from_json(&old.to_json().unwrap()).unwrap();
                saved.set_adaptive_tone(true);
                assert_eq!(saved, old);
                let params = RenderParams::for_region(36, 108, 52, 30);
                let head = cpu
                    .working_image_for_settings(&raw, &params, &current, None)
                    .unwrap();
                let render =
                    |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
                // Populate the shared head in both orders, including a redo.
                let first = if shift == 0 { &old } else { &current };
                let initial = render(first);
                let previous = render(&old);
                let after = render(&current);
                assert!(render(first) == initial);
                assert!(render(&saved) == previous);
                saved.set_adaptive_tone(false);
                saved.set_adaptive_tone(true);
                assert!(saved.set_fixed_recovery(fixed));
                assert!(render(&saved) == after);
                let x = 12 + shift;
                assert!(red(&after, x + 8, 12) > red(&after, x + 12, 12) + 3);
                (red(&previous, x, 12), red(&after, x, 12))
            };
            let a = probe(0);
            let b = probe(4);
            if cfa == "RGGB" {
                assert_eq!((a.0, b.0), (65, 58));
            }
            assert!(a.0.abs_diff(b.0) >= 2);
            assert_eq!(a.1, b.1);
        }
    }
}

#[test]
fn masked_recovery_matches_fit_native_and_export_with_manual_noise_reduction() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        let raw = stripes(cfa, 4);
        let mut edit = adaptive();
        edit.highlights = -75.;
        edit.luma_nr = 35.;
        edit.color_nr = 20.;
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.highlights = edit.highlights;
        mask.adjustments.shadows = edit.shadows;
        let local = DevelopSettings {
            highlights: 0.,
            shadows: 0.,
            masks: vec![mask],
            ..edit.clone()
        };
        let window = (37, 84, 173, 77);
        for params in [RenderParams::for_max_dim(&raw, 1024), RenderParams::full()] {
            let reference = cpu.render(&raw, &edit, &params).unwrap().image;
            let head = cpu
                .working_image_for_settings(&raw, &params, &local, None)
                .unwrap();
            assert!(cpu.render_working(&head, &raw, &local, None).unwrap() == reference);
            if params.downsample == 1 {
                let p = viewport::params(&raw, &local, window).unwrap();
                let patch = cpu
                    .working_image_for_settings(&raw, &p, &local, None)
                    .unwrap();
                let out = viewport::render_checked(&cpu, &patch, &raw, &local, window, None)
                    .unwrap()
                    .unwrap();
                for (row, bytes) in out.rgba.chunks_exact(out.width * 4).enumerate() {
                    let start = ((row + window.1) * reference.width + window.0) * 4;
                    assert!(bytes == &reference.rgba[start..start + bytes.len()]);
                }
            }
        }
    }
}
