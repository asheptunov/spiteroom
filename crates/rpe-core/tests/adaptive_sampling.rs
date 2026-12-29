//! Repeated texture should not change the recovery of an unrelated flat patch.
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, render::viewport, test_support::XTRANS, AdaptiveToneVersion as Rev, CpuRenderer,
    DecodedRaw, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams, RenderedImage,
    Renderer,
};
use std::sync::atomic::AtomicBool;

fn stripes(cfa: &str, columns: usize, pitch: usize, transpose: bool, phase: isize) -> DecodedRaw {
    // One stripe pair per column of the selected measurement grid.
    // Leave a dark band and a small bright target above the translated area.
    let axes = |x, y| if transpose { (y, x) } else { (x, y) };
    let (width, height) = axes(pitch * columns, 96);
    let block = if cfa == XTRANS { 6 } else { 2 };
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Stripe","orientation":"Normal","width":width,"height":height,
        "cfa_pattern":cfa,"bits_per_sample":14,"white_level":16383,
        "black_levels":vec![0.;block*block],"wb_coeffs":[1,1,1,1],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = axes(i % width, i / width);
            let bright = if y < 48 {
                (96..192).contains(&x)
            } else {
                (x as isize + phase).rem_euclid(pitch as isize) as usize >= pitch / 2
            };
            if bright {
                8192
            } else {
                128
            }
        })
        .collect();
    DecodedRaw {
        width,
        height,
        metadata,
        samples,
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
    s
}

fn red(image: &RenderedImage, x: usize, y: usize) -> u8 {
    image.rgba[(y * image.width + x) * 4]
}

fn assert_moving_stripes_cannot_change_flat_target(cfa: &str) {
    let cpu = CpuRenderer::default();
    for (columns, pitch) in [
        (128, 18),
        (128, 24),
        (128, 36),
        (192, 18),
        (192, 24),
        (192, 36),
    ] {
        for transpose in [false, true] {
            let probe = |phase| {
                let raw = stripes(cfa, columns, pitch, transpose, phase);
                // Probe at row 12, where even the coarsest local guide
                // interpolates only the unchanged rows above the stripes.
                let window = if transpose {
                    (0, 12, 24, 168)
                } else {
                    (12, 0, 168, 24)
                };
                let mut s = adaptive();
                let p = viewport::params(&raw, &s, window).unwrap();
                let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
                let sample = |e: &DevelopSettings| {
                    let out = viewport::render_checked(&cpu, &head, &raw, e, window, None)
                        .unwrap()
                        .unwrap();
                    let bright = if transpose {
                        red(&out, 12, 132)
                    } else {
                        red(&out, 132, 12)
                    };
                    [red(&out, 12, 12), bright]
                };
                let mut results = Vec::new();
                for fixed in [false, true] {
                    assert!(s.set_fixed_recovery(fixed));
                    for (h, b) in [
                        (0., 0.),
                        (0., 100.),
                        (-100., 0.),
                        (-100., 100.),
                        (50., -50.),
                    ] {
                        s.highlights = h;
                        s.shadows = b;
                        results.push(sample(&s));
                    }
                }
                results
            };
            let reference = probe(-3);
            assert!(reference[1][0] > reference[0][0] + 20);
            assert!(reference[2][1] < reference[0][1] - 20);
            for phase in [0, 3, 6] {
                assert_eq!(
                    probe(phase),
                    reference,
                    "{cfa} {columns} {pitch} {transpose} {phase}"
                );
            }
        }
    }
}

#[test]
fn moving_stripes_cannot_change_either_flat_target_rggb() {
    assert_moving_stripes_cannot_change_flat_target("RGGB");
}

#[test]
fn moving_stripes_cannot_change_either_flat_target_xtrans() {
    assert_moving_stripes_cannot_change_flat_target(XTRANS);
}

#[test]
fn a_cached_fit_head_replays_prior_measurements_in_either_order() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        let raw = stripes(cfa, 128, 24, false, -3);
        let params = RenderParams::for_max_dim(&raw, 768);
        let mut current = adaptive();
        current.shadows = 100.;
        for fixed in [false, true] {
            assert!(current.set_fixed_recovery(fixed));
            let mut earlier = current.clone();
            earlier.adaptive_tone_version = Rev::LocalContrastV10;
            assert!(earlier.set_fixed_recovery(fixed));
            let mut saved = DevelopSettings::from_json(&earlier.to_json().unwrap()).unwrap();
            saved.set_adaptive_tone(true);
            assert_eq!(saved, earlier);
            let old = cpu.render(&raw, &saved, &params).unwrap().image;
            let new = cpu.render(&raw, &current, &params).unwrap().image;
            assert_eq!(red(&old, 6, 6), 27);
            // The V11 meter is still in use, with the V13 shadow lift.
            let mut metered = current.clone();
            metered.adaptive_tone_version = Rev::LocalContrastV11;
            assert!(metered.set_fixed_recovery(fixed));
            assert_eq!(
                red(&cpu.render(&raw, &metered, &params).unwrap().image, 6, 6),
                50
            );
            assert_eq!(red(&new, 6, 6), 53);
            for (first, a, second, b) in [
                (&saved, &old, &current, &new),
                (&current, &new, &saved, &old),
            ] {
                let head = cpu
                    .working_image_for_settings(&raw, &params, first, None)
                    .unwrap();
                let stop = AtomicBool::new(true);
                assert!(cpu
                    .render_working(&head, &raw, first, Some(&stop))
                    .is_none());
                for (settings, expected) in [(first, a), (second, b), (first, a)] {
                    assert!(&cpu.render_working(&head, &raw, settings, None).unwrap() == expected);
                }
            }
            let shifted = stripes(cfa, 128, 24, false, 3);
            let previous = cpu.render(&shifted, &saved, &params).unwrap().image;
            assert_eq!(red(&previous, 6, 6), 50);
            saved.set_adaptive_tone(false);
            saved.set_adaptive_tone(true);
            assert!(saved.set_fixed_recovery(fixed));
            assert!(cpu.render(&raw, &saved, &params).unwrap().image == new);
        }
    }
}

#[test]
fn masks_and_global_controls_share_measurements_across_fit_native_and_export() {
    let cpu = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        let raw = stripes(cfa, 128, 24, false, -3);
        let mut s = adaptive();
        s.shadows = 100.;
        s.highlights = -100.;
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.highlights = -100.;
        mask.adjustments.shadows = 100.;
        let local = DevelopSettings {
            masks: vec![mask],
            highlights: 0.,
            shadows: 0.,
            ..s.clone()
        };
        let full = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
        for ds in [1, 3, 6] {
            let params = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu
                .working_image_for_settings(&raw, &params, &s, None)
                .unwrap();
            let baseline = cpu.render_working(&head, &raw, &s, None).unwrap();
            assert!(cpu.render_working(&head, &raw, &local, None).unwrap() == baseline);
            for x in [24, 144] {
                assert_eq!(red(&baseline, x / ds, 24 / ds), red(&full, x, 24));
            }
        }
        let window = (7, 14, 213, 19);
        let p = viewport::params(&raw, &local, window).unwrap();
        let head = cpu
            .working_image_for_settings(&raw, &p, &local, None)
            .unwrap();
        let crop = viewport::render_checked(&cpu, &head, &raw, &local, window, None)
            .unwrap()
            .unwrap();
        for (row, bytes) in crop.rgba.chunks_exact(crop.width * 4).enumerate() {
            let i = ((window.1 + row) * full.width + window.0) * 4;
            assert!(bytes == &full.rgba[i..i + bytes.len()]);
        }
    }
}
