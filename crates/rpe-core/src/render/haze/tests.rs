use super::super::tests::{synth_raw, XTRANS};
use super::*;
use crate::{LocalAdjustments, MaskComponent, MaskGeometry, Sharpen};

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
    Field::fit(192, 96, &samples, None).unwrap()
}

#[test]
fn uniform_scene_has_no_spurious_recovery() {
    let samples = vec![[0.35, 0.42, 0.52]; 32 * 24];
    let field = Field::fit(32, 24, &samples, None).unwrap();
    assert_eq!(field.apply([0.5, 0.5], samples[0], 100.), samples[0]);
    let negative = field.apply([0.5, 0.5], samples[0], -100.);
    assert!(negative[0] > samples[0][0]);
    assert_eq!(negative, field.apply([0., 0.], samples[0], -100.));
    assert!(Field::fit(0, 4, &[], None).is_none());
    assert!(Field::fit(257, 1, &[[0.1; 3]; 257], None).is_none());
    assert!(Field::fit(1, 1, &[[f32::NAN; 3]], None).is_none());
    assert!(Field::fit(1, 1, &[], None).is_none());
    assert!(Field::fit(1, 1, &[[0.; 3]], Some(&AtomicBool::new(true))).is_none());
    let tiny = Field::fit(1, 1, &[[0.; 3]], None).unwrap();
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
    let field = Field::fit(192, 96, &samples, None).unwrap();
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

fn edits() -> DevelopSettings {
    DevelopSettings {
        color_nr: 0.,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn bounded_whole_sensor_anchors_match_native_crop_and_preview() {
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
        let s = edits();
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
        let plan = Candidate::prepare(&cpu, &head, &raw, &s, None).unwrap();
        let region = Candidate::prepare(&cpu, &crop, &raw, &s, None).unwrap();
        let preview = Candidate::prepare(&cpu, &coarse, &raw, &s, None).unwrap();
        for other in [&region, &preview] {
            assert_eq!(plan.field().dimensions(), other.field().dimensions());
            assert_eq!(plan.field().airlight(), other.field().airlight());
            assert_eq!(
                plan.field().apply([0.7, 0.6], [0.4; 3], 100.),
                other.field().apply([0.7, 0.6], [0.4; 3], 100.)
            );
        }
        assert!(plan.field().dimensions().0 <= 256);
        for amount in [-75., 75.] {
            let full = plan.render(amount, None).unwrap();
            assert_eq!(
                crop_rendered(full, 734, 132, 87, 71),
                region.render(amount, None).unwrap()
            );
        }
        let darker = DevelopSettings {
            exposure: -0.6,
            ..s.clone()
        };
        let changed = Candidate::prepare(&cpu, &crop, &raw, &darker, None).unwrap();
        assert_ne!(changed.field().airlight(), plan.field().airlight());
    }
}

#[test]
fn no_default_change_and_local_coverage_matches_global_for_either_sign() {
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
    let s = edits();
    let stop = AtomicBool::new(true);
    assert!(Candidate::prepare(&cpu, &head, &raw, &s, Some(&stop)).is_none());
    let plan = Candidate::prepare(&cpu, &head, &raw, &s, None).unwrap();
    assert!(plan.render(80., Some(&stop)).is_none());
    let before = cpu.render_working(&head, &raw, &s, None).unwrap();
    assert_eq!(before, plan.render(0., None).unwrap());
    for amount in [-100., 100.] {
        let global = plan.render(amount, None).unwrap();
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
        let scoped = Candidate::prepare(&cpu, &head, &raw, &local, None)
            .unwrap()
            .render(0., None)
            .unwrap();
        for (i, px) in scoped.rgba.chunks_exact(4).enumerate() {
            let expected = if i % 120 < 60 { &before } else { &global };
            assert_eq!(px, &expected.rgba[i * 4..i * 4 + 4]);
        }
        local.masks[0].adjustments.exposure = 1.;
        assert!(Candidate::prepare(&cpu, &head, &raw, &local, None).is_none());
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
            let rgb = super::display_response([l; 3], u);
            assert!(rgb[0] >= previous && rgb[0] <= 1.);
            assert!((rgb[0] - rgb[1]).abs() < 1e-6);
            assert!((rgb[0] - rgb[2]).abs() < 1e-6);
            previous = rgb[0];
        }
    }
    let warm = [0.65, 0.55, 0.45];
    let softened = super::display_response(warm, -0.5);
    let cleared = super::display_response(warm, 0.5);
    assert_eq!(super::display_response(warm, 0.), warm);
    assert!(softened[0] - softened[2] < 0.2);
    assert!(cleared[0] - cleared[2] > 0.2);
}
