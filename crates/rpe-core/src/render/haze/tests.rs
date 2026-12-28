use super::super::tests::{synth_raw, XTRANS};
use super::*;
use crate::{LocalAdjustments, MaskComponent, MaskGeometry, Sharpen};

fn parts(model: &Model) -> (&Arc<Field>, Option<Mist>) {
    let Model::Display { field, mist } = model else {
        panic!("a 2.1 edit must not use the Dehaze of 2.2")
    };
    (field, *mist)
}

const Y: [f32; 3] = color::WorkingSpace::LinearSrgb.to_xyz_matrix()[1];

fn scene() -> Field {
    let samples: Vec<_> = (0..96)
        .flat_map(|y| {
            (0..192).map(move |x| {
                if y < 20 {
                    if x == 96 {
                        [0.008; 3]
                    } else {
                        [0.76, 0.81, 0.90]
                    }
                } else {
                    let j = if (x + y) & 1 == 0 { 0.025 } else { 0.47 };
                    let haze = if x < 96 { 0. } else { 0.48 };
                    [j * (1. - haze) + haze * 0.81; 3]
                }
            })
        })
        .collect();
    Field::fit(192, 96, Y, &samples, None).unwrap()
}

#[test]
fn uniform_scene_has_no_spurious_recovery() {
    let samples = vec![[0.35, 0.42, 0.52]; 32 * 24];
    let field = Field::fit(32, 24, Y, &samples, None).unwrap();
    assert_eq!(field.apply([0.5, 0.5], samples[0], 100.), samples[0]);
    let negative = field.apply([0.5, 0.5], samples[0], -100.);
    assert!(negative[0] > samples[0][0]);
    assert_eq!(negative, field.apply([0., 0.], samples[0], -100.));
    assert!(Field::fit(0, 4, Y, &[], None).is_none());
    assert!(Field::fit(257, 1, Y, &[[0.1; 3]; 257], None).is_none());
    assert!(Field::fit(1, 1, Y, &[[f32::NAN; 3]], None).is_none());
    assert!(Field::fit(1, 1, Y, &[], None).is_none());
    assert!(Field::fit(1, 1, Y, &[[0.; 3]], Some(&AtomicBool::new(true))).is_none());
    let tiny = Field::fit(1, 1, Y, &[[0.; 3]], None).unwrap();
    assert_eq!(tiny.apply([1., 1.], [0.; 3], 100.), [0.; 3]);
}

#[test]
fn far_texture_gains_contrast_without_crushing_the_clear_foreground() {
    let field = scene();
    let contrast = |u, amount| {
        let sample = |v| field.apply([u, 0.65], [v; 3], amount)[1];
        sample(0.63) - sample(0.40)
    };
    let base = contrast(0.75, 0.);
    let cut = contrast(0.75, 100.);
    let add = contrast(0.75, -100.);
    eprintln!(
        "airlight={:?} far contrast -100={add:.4} zero={base:.4} +100={cut:.4} clear={:.4}",
        field.airlight(),
        contrast(0.25, 100.)
    );
    assert!(cut > base * 1.18 && add < base * 0.9);
    assert!((contrast(0.25, 100.) - base).abs() < 0.002);
    for v in [0.025, 0.47] {
        assert!((field.apply([0.25, 0.65], [v; 3], 100.)[1] - v).abs() < 0.002);
    }
}

#[test]
fn bright_sky_and_thin_branches_do_not_grow_halos_or_new_clipping() {
    let field = scene();
    let sky = [0.76, 0.81, 0.90];
    let mut worst = 0f32;
    for amount in [-100., 100.] {
        let far = field.apply([0.25, 0.10], sky, amount);
        for x in 80..112 {
            let uv = [(x as f32 + 0.5) / 192., 0.10];
            let near = field.apply(uv, sky, amount);
            for c in 0..3 {
                worst = worst.max((near[c] - far[c]).abs());
            }
            // A dark subpixel branch that was absent from the map.
            let dark = field.apply(uv, [0.008; 3], amount);
            assert!(dark.iter().all(|v| *v > 0. && *v < 0.08));
        }
    }
    eprintln!("worst adjacent sky delta {worst:.6} linear");
    assert!(worst < 0.003);
    let white = [0.93, 0.97, 1.12];
    assert_eq!(field.apply([0.75, 0.65], white, 100.), white);
}

#[test]
fn a_branch_does_not_leave_a_bright_rim_in_unclipped_haze() {
    // The sky here is well below the bright-pixel protection threshold.
    // A successful result must actually move the sky and keep it uniform.
    let sky = [0.52, 0.56, 0.62];
    let samples: Vec<_> = (0..96)
        .flat_map(|y| {
            (0..192).map(move |x| {
                if y < 12 {
                    [0.92; 3]
                } else if x == 96 {
                    [0.01; 3]
                } else {
                    sky
                }
            })
        })
        .collect();
    let field = Field::fit(192, 96, Y, &samples, None).unwrap();
    for amount in [-100., 100.] {
        let far = field.apply([0.25, 0.5], sky, amount);
        let mut worst = 0f32;
        for x in 80..112 {
            if x == 96 {
                continue;
            }
            let near = field.apply([(x as f32 + 0.5) / 192., 0.5], sky, amount);
            worst = worst.max((near[1] - far[1]).abs());
        }
        eprintln!("unclipped haze {amount} far={far:?} worst rim={worst:.5}");
        assert!((far[1] - sky[1]).abs() > 0.02);
        assert!(worst < 0.004);
    }
}

#[test]
fn signed_response_is_continuous_monotone_and_bounded() {
    let field = scene();
    let uv = [0.75, 0.65];
    for rgb in [[0.4; 3], [0.2, 0.5, 0.65], [0.0001, 0.1, 0.5]] {
        assert_eq!(field.apply(uv, rgb, 0.), rgb);
        let mut previous = field.apply(uv, rgb, -100.);
        for step in -999..=1000 {
            let current = field.apply(uv, rgb, step as f32 / 10.);
            for i in 0..3 {
                assert!((0.0..=1.).contains(&current[i]));
                assert!(current[i] <= previous[i] + 1e-6 && previous[i] - current[i] < 0.001);
            }
            previous = current;
        }
    }
    let mut previous = 0.;
    for i in 0..=1000 {
        let v = field.apply(uv, [i as f32 * 0.001; 3], 100.)[1];
        assert!(v >= previous);
        previous = v;
    }
}

#[test]
fn adding_haze_respects_brightness_and_retains_neutral_order_and_highlights() {
    let dark = Mist::fit(vec![0.25; 256], false);
    let bright = Mist::fit(vec![1.; 256], false);
    let at = |m: Mist| display_response([0.1; 3], -0.5, Some(m))[0];
    assert!(at(bright) > at(dark) + 0.1);
    for m in [
        dark,
        bright,
        Mist::fit((0..100).map(|i| i as f32 / 100.).collect(), false),
    ] {
        let mut previous = vec![0.; 4097];
        for i in 0..=100 {
            let strength = -(i as f32) / 100.;
            let mut last = 0.;
            for (j, prior) in previous.iter_mut().enumerate() {
                let pixel = [j as f32 / 4096.; 3];
                let out = display_response(pixel, strength, Some(m));
                assert!(out[0] >= *prior - 1e-6 && out[0] >= last - 1e-6);
                assert!(out.iter().all(|c| (*c - out[0]).abs() < 1e-6));
                *prior = out[0];
                last = out[0];
            }
            for rgb in [
                [1., 0.998, 0.],
                [1., 0.96, 0.5],
                [0.79, 0.995, 0.6],
                [0.8, 0.9, 0.994],
            ] {
                let old = display_response(rgb, strength, None);
                let new = display_response(rgb, strength, Some(m));
                for c in 0..3 {
                    assert!((0.0..=1.0).contains(&new[c]));
                    if (old[c] * 255.).round() < 255. {
                        assert!((new[c] * 255.).round() < 255.);
                    }
                }
            }
        }
    }
}

#[test]
fn reactivating_adaptive_dehaze_selects_both_current_responses() {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(
        128,
        96,
        4096,
        [1.; 4],
        None,
        |x, _| if x < 90 { 90 } else { 1900 },
    );
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |edit: &DevelopSettings| cpu.render_working(&head, &raw, edit, None).unwrap();
    let mut v1 = DevelopSettings::default();
    crate::develop::set_spatial_dehaze(&mut v1, true);
    assert!(!v1.scene_haze && !v1.spatial_dehaze && !v1.scene_dehaze);
    let saved = edits().to_json().unwrap();
    assert!(!saved.contains("scene_haze") && !saved.contains("scene_dehaze"));
    let mut current = DevelopSettings::from_json(&saved).unwrap();
    crate::develop::set_spatial_dehaze(&mut current, true);
    assert_eq!(current, edits());
    crate::develop::set_spatial_dehaze(&mut current, false);
    crate::develop::set_spatial_dehaze(&mut current, true);
    assert!(current.scene_haze && current.scene_dehaze);
    assert_eq!(
        DevelopSettings::from_json(&current.to_json().unwrap()).unwrap(),
        current
    );
    for space in [
        color::WorkingSpace::LinearSrgb,
        color::WorkingSpace::LinearProPhoto,
    ] {
        if space == color::WorkingSpace::LinearProPhoto {
            current.set_profile(crate::Profile::Linear);
            assert!(current.set_working_space(space));
        }
        for amount in [0., 50., -50.] {
            current.dehaze = amount;
            let previous = DevelopSettings {
                scene_dehaze: false,
                ..current.clone()
            };
            let saved = previous.to_json().unwrap();
            assert!(!saved.contains("scene_dehaze"));
            let mut loaded = DevelopSettings::from_json(&saved).unwrap();
            crate::develop::set_spatial_dehaze(&mut loaded, true);
            assert_eq!(loaded, previous);
            let legacy = DevelopSettings {
                scene_haze: false,
                ..previous.clone()
            };
            assert_eq!(render(&previous) == render(&current), amount <= 0.);
            assert_eq!(render(&legacy) == render(&previous), amount >= 0.);
        }
    }
}

/// These tests cover the Dehaze of 2.0 and 2.1. `version_tests.rs` has 2.2.
fn edits() -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: V2Minor::V2_1,
        spatial_dehaze: true,
        color_nr: 0.,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn scene_sampling_is_independent_of_worker_count_and_honors_cancellation() {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(199, 147, 4096, [1.; 4], None, |x, y| {
        ((19 * x + 79 * y) % 3001) as u16
    });
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let stop = AtomicBool::new(true);
    let pool = |n| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap()
    };
    let (serial, parallel) = (pool(1), pool(3));
    for dehaze in [-50., 50.] {
        let s = DevelopSettings {
            dehaze,
            scene_haze: true,
            scene_dehaze: true,
            ..edits()
        };
        let pipeline = DisplayPipeline::new(&raw, &s, &cpu).unwrap();
        assert!(Pass::prepare(&head, &raw, &s, &pipeline, Some(&stop)).is_none());
        // Force each pool to perform its own measurement.
        let render = || cpu.render_working(&head.clone(), &raw, &s, None).unwrap();
        assert_eq!(serial.install(render), parallel.install(render));
    }
}

#[test]
fn drag_reuses_the_field_until_the_scene_inputs_change() {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(177, 99, 4096, [1.; 4], None, |x, y| {
        ((7 * x + 43 * y) % 3017) as u16
    });
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let mut s = DevelopSettings {
        dehaze: -70.,
        scene_haze: true,
        scene_dehaze: true,
        ..edits()
    };
    let prepare = |s: &DevelopSettings| {
        let pipeline = DisplayPipeline::new(&raw, s, &cpu).unwrap();
        Pass::prepare(&head, &raw, s, &pipeline, None).unwrap()
    };
    let first = prepare(&s).unwrap();
    s.dehaze = 0.;
    assert!(prepare(&s).is_none());
    let mut mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.; 2],
        end: [1.; 2],
    });
    mask.adjustments.dehaze = 80.;
    s.masks.push(mask);
    let positive = prepare(&s).unwrap();
    assert!(Arc::ptr_eq(parts(&first.model).0, parts(&positive.model).0));
    assert!(parts(&positive.model).1.unwrap().removal.is_some());
    s.dehaze = -35.;
    s.scene_dehaze = false;
    let saved = prepare(&s).unwrap();
    assert!(Arc::ptr_eq(parts(&first.model).0, parts(&saved.model).0));
    assert!(parts(&saved.model).1.unwrap().removal.is_none());

    let mut previous = Arc::clone(parts(&saved.model).0);
    let mut changed = |edit: &DevelopSettings| {
        let current = Arc::clone(parts(&prepare(edit).unwrap().model).0);
        assert!(!Arc::ptr_eq(&previous, &current));
        previous = current;
    };
    s.exposure = 0.5;
    changed(&s);
    s.contrast = 35.;
    changed(&s);
    s.white_balance = WhiteBalance::Custom {
        temperature: 3500.,
        tint: 20.,
    };
    changed(&s);
    s.vibrance = -30.;
    changed(&s);
    s.color_grade.global.luma = -20.;
    changed(&s);
    s.set_profile(Profile::Linear);
    changed(&s);
    assert!(s.set_working_space(color::WorkingSpace::LinearProPhoto));
    changed(&s);
}

#[test]
fn cancellation_during_analysis_does_not_evict_the_last_complete_result() {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(48, 48, 4096, [1.; 4], None, |_, _| 1000);
    let s = edits();
    let p = DisplayPipeline::new(&raw, &s, &cpu).unwrap();
    let cache = Cache::default();
    let stop = AtomicBool::new(false);
    let kind = Kind::Display { scene: false };
    let model = || Model::Display {
        field: Arc::new(scene()),
        mist: None,
    };
    let original = cache
        .resolve(&p, s.profile, kind, None, || Some(model()))
        .unwrap();
    let mut next = DisplayPipeline::new(&raw, &s, &cpu).unwrap();
    next.exposure_gain *= 2.;
    let cancelled = cache.resolve(&next, s.profile, kind, Some(&stop), || {
        stop.store(true, Ordering::Relaxed);
        Some(model())
    });
    assert!(cancelled.is_none());
    assert!(cache
        .resolve(&p, s.profile, kind, Some(&stop), || unreachable!())
        .is_none());
    let after = cache
        .resolve(&p, s.profile, kind, None, || unreachable!())
        .unwrap();
    assert!(Arc::ptr_eq(parts(&original).0, parts(&after).0));
}

#[test]
fn bounded_whole_sensor_anchors_match_native_crop_and_preview() {
    for scene_haze in [false, true] {
        check_anchors(scene_haze);
    }
}

fn check_anchors(scene_haze: bool) {
    let cpu = CpuRenderer::default();
    let mut raw = synth_raw(
        1320,
        312,
        4096,
        [1.; 4],
        Some([32, 12, 1248, 288]),
        |x, y| {
            if x < 32 || y < 12 {
                4095
            } else if y < 90 {
                1350
            } else if x < 600 {
                175
            } else {
                710
            }
        },
    );
    for pattern in ["RGGB", XTRANS] {
        raw.metadata.cfa_pattern = pattern.into();
        let mut s = edits();
        s.scene_haze = scene_haze;
        s.scene_dehaze = scene_haze;
        let head = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let crop = cpu
            .working_image(&raw, &RenderParams::for_region(734, 132, 87, 71), None)
            .unwrap();
        let coarse = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample: 8,
                    region: None,
                },
                None,
            )
            .unwrap();
        let analysis = |head, base: &DevelopSettings| {
            let settings = DevelopSettings {
                dehaze: 75.,
                ..base.clone()
            };
            let p = DisplayPipeline::new(&raw, &settings, &cpu).unwrap();
            Pass::prepare(head, &raw, &settings, &p, None)
                .unwrap()
                .unwrap()
        };
        let pass = analysis(&head, &s);
        let (field, mist) = parts(&pass.model);
        for other in [&crop, &coarse] {
            let other = analysis(other, &s);
            let (other, other_mist) = parts(&other.model);
            assert_eq!(other_mist.is_some(), scene_haze);
            assert_eq!(
                display_response([0.4, 0.55, 0.25], 0.75, mist),
                display_response([0.4, 0.55, 0.25], 0.75, other_mist)
            );
            assert_eq!(field.dimensions(), other.dimensions());
            assert_eq!(field.airlight(), other.airlight());
            assert_eq!(
                field.apply([0.7, 0.6], [0.4; 3], 100.),
                other.apply([0.7, 0.6], [0.4; 3], 100.)
            );
        }
        assert!(field.dimensions().0 <= 256);
        for dehaze in [-75., 75.] {
            let settings = DevelopSettings {
                dehaze,
                ..s.clone()
            };
            let render = |h| cpu.render_working(h, &raw, &settings, None).unwrap();
            assert_eq!(
                crop_rendered(render(&head), 734, 132, 87, 71),
                render(&crop)
            );
        }
        let darker = DevelopSettings {
            exposure: -0.6,
            ..s.clone()
        };
        let darker = analysis(&crop, &darker);
        assert_ne!(parts(&darker.model).0.airlight(), field.airlight());
    }
}

#[test]
fn no_default_change_and_local_coverage_matches_global_for_either_sign() {
    for scene_haze in [false, true] {
        check_masks(scene_haze);
    }
}

fn check_masks(scene_haze: bool) {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(120, 88, 4096, [1.; 4], None, |_, y| {
        if y < 24 {
            1550
        } else {
            570
        }
    });
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let mut s = edits();
    s.scene_haze = scene_haze;
    s.scene_dehaze = scene_haze;
    let stop = AtomicBool::new(true);
    let render = |edits: &DevelopSettings| cpu.render_working(&head, &raw, edits, None).unwrap();
    let legacy = DevelopSettings {
        spatial_dehaze: false,
        ..s.clone()
    };
    let before = render(&legacy);
    assert_eq!(before, render(&s));
    for amount in [-100., 100.] {
        let active = DevelopSettings {
            dehaze: amount,
            ..s.clone()
        };
        assert!(cpu
            .render_working(&head, &raw, &active, Some(&stop))
            .is_none());
        let global = render(&active);
        assert_ne!(
            global,
            render(&DevelopSettings {
                dehaze: amount,
                ..legacy.clone()
            })
        );
        let mut v1 = DevelopSettings {
            process_version: ProcessVersion::V1,
            ..active.clone()
        };
        let old = render(&v1);
        v1.spatial_dehaze = false;
        assert_eq!(old, render(&v1));
        assert_ne!(global.rgba, before.rgba);
        let mut local = s.clone();
        local.masks.push(Mask {
            name: None,
            components: vec![MaskComponent::new(MaskGeometry::Rect {
                min: [0.5, 0.],
                max: [1., 1.],
                feather: 0.,
            })],
            adjustments: LocalAdjustments {
                dehaze: amount,
                ..Default::default()
            },
            opacity: 1.,
            invert: false,
        });
        let scoped = render(&local);
        for (i, px) in scoped.rgba.chunks_exact(4).enumerate() {
            let expected = if i % 120 < 60 { &before } else { &global };
            assert_eq!(px, &expected.rgba[i * 4..i * 4 + 4]);
        }
        local.masks[0].adjustments.exposure = 1.;
        local.masks[0].adjustments.noise = 45.;
        let mixed = render(&local);
        assert_ne!(mixed, scoped);
        local.dehaze = -amount;
        let cancelled = render(&local);
        local.dehaze = 0.;
        local.masks[0].adjustments.dehaze = 0.;
        let no_haze = render(&local);
        for y in 0..88 {
            let row = 4 * (120 * y + 60)..4 * (120 * y + 120);
            assert_eq!(cancelled.rgba[row.clone()], no_haze.rgba[row]);
        }
    }
    assert_eq!(before, cpu.render_working(&head, &raw, &s, None).unwrap());
}
#[test]
fn display_response_preserves_neutrals_and_monotone_ramps() {
    for step in -10..=10 {
        let u = step as f32 * 0.1;
        let mut previous = 0.;
        for i in 0..=256 {
            let l = i as f32 / 256.;
            let rgb = super::display_response([l; 3], u, None);
            assert!(rgb[0] >= previous && rgb[0] <= 1.);
            assert!((rgb[0] - rgb[1]).abs() < 1e-6);
            assert!((rgb[0] - rgb[2]).abs() < 1e-6);
            previous = rgb[0];
        }
    }
    let warm = [0.65, 0.55, 0.45];
    let softened = super::display_response(warm, -0.5, None);
    let cleared = super::display_response(warm, 0.5, None);
    assert_eq!(super::display_response(warm, 0., None), warm);
    assert!(softened[0] - softened[2] < 0.2);
    assert!(cleared[0] - cleared[2] > 0.2);
}
