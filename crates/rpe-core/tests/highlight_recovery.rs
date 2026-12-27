//! Synthetic known-exposure plates for sensor clipping recovery (#493).
use rpe_core::{
    color, render::highlight_recovery::Plan, CpuRenderer, DecodedRaw, DevelopSettings,
    ProcessVersion, Profile, RenderParams, Sharpen, WorkingImage,
};
use std::sync::atomic::AtomicBool;

use rpe_core::test_support::XTRANS;
const W: usize = 120;
const H: usize = 96;

fn mosaic(pattern: &str, fill: impl Fn(usize, usize) -> [f32; 3]) -> DecodedRaw {
    let period = if pattern == XTRANS { 6 } else { 2 };
    let metadata = serde_json::from_value(serde_json::json!({
        "make": "Synthetic", "model": "clipping test", "orientation": "Normal",
        "width": W, "height": H, "cfa_pattern": pattern, "bits_per_sample": 14,
        "white_level": 4160, "black_levels": ([64.;4]), "wb_coeffs": ([1.;4]),
        "color_matrix": color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..W * H)
        .map(|i| {
            let (x, y) = (i % W, i / W);
            let c = match pattern.as_bytes()[(y % period) * period + x % period] {
                b'R' => 0,
                b'G' => 1,
                _ => 2,
            };
            64 + (fill(x, y)[c].min(1.) * 4096.).round() as u16
        })
        .collect();
    DecodedRaw {
        width: W,
        height: H,
        samples,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn patch(pattern: &str, expected: [f32; 3]) -> DecodedRaw {
    mosaic(pattern, |x, y| {
        if (36..84).contains(&x) && (24..72).contains(&y) {
            expected
        } else {
            expected.map(|v| v * 0.5)
        }
    })
}

fn head(
    raw: &DecodedRaw,
    downsample: usize,
    region: Option<(usize, usize, usize, usize)>,
) -> WorkingImage {
    CpuRenderer::default()
        .working_image(raw, &RenderParams { downsample, region }, None)
        .unwrap()
}

#[test]
fn one_or_two_clipped_channels_use_local_color_and_keep_measured_values() {
    for pattern in ["RGGB", "BGGR", XTRANS] {
        for expected in [[1.5, 0.625, 0.5], [1.5, 1.125, 0.625], [0.25, 1.25, 1.5]] {
            let raw = patch(pattern, expected);
            for ds in [1, 2, 3, 6] {
                let input = head(&raw, ds, None);
                let plan = Plan::build(&input, &raw, None).unwrap();
                let counts = plan.counts();
                if pattern != XTRANS {
                    // The plate is aligned to each of these sensor grids.
                    assert_eq!(counts.recovered_partial, counts.one + counts.two);
                }
                let missing = expected.iter().filter(|&&v| v >= 1.).count();
                assert!(counts.recovered_partial > 0 && counts.all == 0);
                if missing == 1 {
                    assert!(counts.one > 0);
                } else {
                    assert!(counts.two > 0);
                }
                let (x, y) = (60 / ds, 48 / ds);
                let camera = input.camera_rgb()[y * input.width + x];
                let restored = plan.apply(x, y, camera);
                for c in 0..3 {
                    if expected[c] < 1. {
                        assert_eq!(restored[c], camera[c]);
                    }
                    assert!(
                        (restored[c] - expected[c]).abs() < 1e-5,
                        "{pattern} 1/{ds}: {restored:?}, expected {expected:?}"
                    );
                }
                let corner = input.camera_rgb()[0];
                assert_eq!(plan.apply(0, 0, corner), corner);
            }
        }
    }
}

#[test]
fn no_hue_transfer_from_unrelated_colors_or_unsupported_solid_clips() {
    for raw in [
        mosaic("RGGB", |_, _| [1., 0.25, 0.125]),
        mosaic("RGGB", |x, _| {
            if x < 60 {
                [1., 0.25, 0.125]
            } else {
                [0.8, 0.125, 0.4]
            }
        }),
        mosaic("RGGB", |_, _| [0.999, 0.25, 0.125]),
        // A single saturated green photosite must not mark the entire channel.
        mosaic("RGGB", |x, y| {
            if (x, y) == (51, 30) {
                [1.; 3]
            } else {
                [0.25; 3]
            }
        }),
    ] {
        let mut input = head(&raw, 1, None);
        let unmodified = input.clone();
        assert!(Plan::build(&input, &raw, Some(&AtomicBool::new(true))).is_none());
        let plan = Plan::build(&input, &raw, None).unwrap();
        assert_eq!(plan.counts().recovered_partial, 0);
        plan.apply_to(&mut input);
        assert_eq!(input, unmodified);
    }
}

#[test]
fn reconstruction_follows_the_surviving_gradient_through_sensor_white() {
    // One intensity per Bayer block. The red channel loses its gradient
    // halfway across the plate. Green and blue still encode it.
    let red = |i: usize| 0.5 + i as f32 / 64.;
    let raw = mosaic("RGGB", |x, _| {
        let energy = red(x / 2);
        [energy, energy * 0.5, energy * 0.25]
    });
    let input = head(&raw, 2, None);
    let plan = Plan::build(&input, &raw, None).unwrap();
    for x in 20..48 {
        let camera = input.camera_rgb()[24 * input.width + x];
        let adjusted = plan.apply(x, 24, camera);
        assert!((adjusted[0] - red(x)).abs() < 1e-5, "x={x}: {adjusted:?}");
        assert_eq!(adjusted[1..], camera[1..]);
    }
}

#[test]
fn conflicting_neighbors_are_not_evidence_for_a_new_color() {
    // Each side could individually explain the two-channel clipping, but
    // neither side can be preferred from the only surviving blue samples.
    let raw = mosaic("RGGB", |x, _| match x {
        0..48 => [0.875, 0.5, 0.25],
        48..72 => [1., 1., 0.5],
        _ => [0.5, 0.875, 0.25],
    });
    let input = head(&raw, 2, None);
    let plan = Plan::build(&input, &raw, None).unwrap();
    let center = input.camera_rgb()[24 * input.width + 30];
    assert!(plan.counts().two > 0);
    assert_eq!(plan.apply(30, 24, center), center);
}

#[test]
fn fully_clipped_is_flat_and_neutral_in_as_shot_light() {
    let mut raw = mosaic(XTRANS, |_, _| [1.; 3]);
    raw.metadata.wb_coeffs = [2., 1., 1.5, 1.];
    let input = head(&raw, 1, None);
    let plan = Plan::build(&input, &raw, None).unwrap();
    assert_eq!(plan.counts().all, W * H / 36);
    for y in 0..H {
        for x in 0..W {
            let [r, g, b] = plan.apply(x, y, input.camera_rgb()[y * W + x]);
            assert_eq!([2. * r, g, 1.5 * b], [2.; 3]);
        }
    }
}

#[test]
fn fully_saturated_odd_active_edges_keep_as_shot_neutral_at_every_scale() {
    for pattern in ["RGGB", XTRANS] {
        let mut raw = mosaic(pattern, |x, y| {
            if (3..116).contains(&x) && (5..90).contains(&y) {
                [1.; 3]
            } else {
                [0.; 3]
            }
        });
        raw.metadata.crop_area = Some([3, 5, 113, 85]);
        raw.metadata.wb_coeffs = [2., 1., 1.5, 1.];
        for ds in [1, 2, 3, 5, 6] {
            let input = head(&raw, ds, None);
            let plan = Plan::build(&input, &raw, None).unwrap();
            for (i, &camera) in input.camera_rgb().iter().enumerate() {
                let (x, y) = (i % input.width, i / input.width);
                let [r, g, b] = plan.apply(x, y, camera);
                assert_eq!([2. * r, g, 1.5 * b], [2.; 3], "{pattern} 1/{ds} at {x},{y}");
            }
        }
    }
}

#[test]
fn narrow_or_incomplete_highlights_cannot_borrow_saturation_from_the_border() {
    for pattern in ["RGGB", XTRANS] {
        let mut raw = mosaic(pattern, |x, y| {
            if x == 115 || y == 89 || !(3..116).contains(&x) || !(5..90).contains(&y) {
                [1.; 3]
            } else {
                [0.5; 3]
            }
        });
        for area in [[3, 5, 113, 85], [115, 5, 1, 85], [3, 89, 113, 1]] {
            raw.metadata.crop_area = Some(area);
            let input = head(&raw, 1, None);
            let plan = Plan::build(&input, &raw, None).unwrap();
            assert_eq!(plan.counts().all, 0);
            assert_eq!(plan.counts().recovered_partial, 0);
        }
    }
}

#[test]
fn old_and_new_edge_recovery_remain_distinct_on_the_same_cached_head() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let mut raw = mosaic(pattern, |_, _| [1.; 3]);
        raw.metadata.crop_area = Some([1, 3, 113, 85]);
        raw.metadata.wb_coeffs = [2., 1., 1.5, 1.];
        let old = DevelopSettings {
            profile: Profile::Linear,
            process_version: ProcessVersion::V2,
            v2_minor: rpe_core::V2Minor::LATEST,
            adaptive_tone: true,
            highlights: -100.,
            exposure: -3.,
            color_nr: 0.,
            sharpen: Sharpen {
                amount: 0.,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut new = old.clone();
        new.set_adaptive_tone(false);
        new.set_adaptive_tone(true);
        let input = head(&raw, 1, None);
        let render = |s| cpu.render_working(&input, &raw, s, None).unwrap();
        let previous = render(&old);
        let fixed = render(&new);
        let last = fixed.rgba.len() - 4;
        assert_ne!(&previous.rgba[..4], &previous.rgba[last..]);
        assert!(fixed.rgba.chunks_exact(4).all(|p| p == &fixed.rgba[..4]));
        assert_eq!(previous, render(&old));
        assert_eq!(fixed, render(&new));
        let corner = head(&raw, 1, Some((106, 78, 7, 7)));
        let crop = cpu.render_working(&corner, &raw, &new, None).unwrap();
        assert!(crop.rgba.chunks_exact(4).all(|p| p == &fixed.rgba[..4]));
    }
}

#[test]
fn region_aligned_to_an_odd_sensor_origin_uses_evidence_outside_crop() {
    for pattern in ["RGGB", XTRANS] {
        let raw = patch(pattern, [1.5, 0.625, 0.5]);
        for ds in [1, 3, 5] {
            let mut full = head(&raw, ds, None);
            let (x, y) = (45 / ds, 35 / ds);
            let mut crop = head(&raw, ds, Some((x * ds, y * ds, 30, 30)));
            let plan = Plan::build(&crop, &raw, None).unwrap();
            assert!(plan.counts().recovered_partial > 0);
            plan.apply_to(&mut crop);
            Plan::build(&full, &raw, None).unwrap().apply_to(&mut full);
            for j in 0..crop.height {
                let i = (j + y) * full.width + x;
                assert_eq!(
                    &crop.camera_rgb()[j * crop.width..(j + 1) * crop.width],
                    &full.camera_rgb()[i..i + crop.width]
                );
            }
        }
    }
}

#[test]
fn adaptive_highlights_only_repair_physical_clips_and_match_export_tiles() {
    use rpe_core::Renderer;
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = patch(pattern, [1.5, 0.625, 0.5]);
        let mut unclipped = patch(pattern, [1.5, 0.625, 0.5]);
        // Nearly identical normalization but all photosites below saturation.
        unclipped.metadata.white_level += 1;
        let mut settings = DevelopSettings {
            profile: Profile::Linear,
            exposure: -2.,
            color_nr: 0.,
            adaptive_tone: true,
            process_version: ProcessVersion::V2,
            v2_minor: rpe_core::V2Minor::LATEST,
            sharpen: Sharpen {
                amount: 0.,
                ..Default::default()
            },
            ..Default::default()
        };
        for ds in [1, 2, 3, 6] {
            let full = RenderParams {
                downsample: ds,
                region: None,
            };
            let tile = RenderParams {
                downsample: ds,
                region: Some((42, 30, 36, 36)),
            };
            let cached = head(&raw, ds, None);
            let center = ((48 / ds) * cached.width + 60 / ds) * 4;
            settings.highlights = 0.;
            let base = cpu.render_working(&cached, &raw, &settings, None).unwrap();
            settings.highlights = -100.;
            let output = cpu.render_working(&cached, &raw, &settings, None).unwrap();
            let reference = cpu.render(&unclipped, &settings, &full).unwrap().image;
            assert!(output.rgba[center] > reference.rgba[center] + 6);
            let crop = cpu.render(&raw, &settings, &tile).unwrap().image;
            for row in 0..crop.height {
                let start = ((30 / ds + row) * output.width + 42 / ds) * 4;
                let n = crop.width * 4;
                assert_eq!(
                    &crop.rgba[row * n..(row + 1) * n],
                    &output.rgba[start..start + n]
                );
            }
            settings.highlights = 0.;
            assert_eq!(
                cpu.render_working(&cached, &raw, &settings, None).unwrap(),
                base
            );
        }
    }
}

#[test]
fn exposure_reveals_recovered_values_without_changing_v1() {
    let raw = patch("RGGB", [1.5, 0.625, 0.5]);
    let input = head(&raw, 2, None);
    let mut candidate = input.clone();
    Plan::build(&input, &raw, None)
        .unwrap()
        .apply_to(&mut candidate);
    let render = |head: &WorkingImage, exposure| {
        let image = CpuRenderer::default()
            .render_working(
                head,
                &raw,
                &DevelopSettings {
                    process_version: ProcessVersion::V1,
                    exposure,
                    profile: Profile::Linear,
                    color_nr: 0.,
                    luma_nr: 0.,
                    sharpen: Sharpen {
                        amount: 0.,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let i = (24 * image.width + 30) * 4;
        color::srgb_linearize(f32::from(image.rgba[i]) / 255.)
    };
    assert!((render(&candidate, -1.) - 0.75).abs() < 0.01);
    assert!((render(&candidate, -2.) - 0.375).abs() < 0.01);
    assert!((render(&input, -1.) - 0.5).abs() < 0.01);
    assert_eq!(input, head(&raw, 2, None));
}

#[test]
fn colored_clips_under_a_gradient_match_global_endpoints_and_native_crops() {
    use rpe_core::{render::viewport, Mask, MaskGeometry, Renderer, WhiteBalance};
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let mut raw = patch(pattern, [1.5, 1.125, 0.625]);
        raw.metadata.wb_coeffs = [1.8, 1., 1.35, 1.];
        let mut gradient = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.42, 0.5],
            end: [0.58, 0.5],
        });
        gradient.adjustments.highlights = -100.;
        for (exposure, white_balance) in [
            (-3., WhiteBalance::AsShot),
            (
                -1.,
                WhiteBalance::Custom {
                    temperature: 3200.,
                    tint: -30.,
                },
            ),
            (
                0.5,
                WhiteBalance::Custom {
                    temperature: 7600.,
                    tint: 25.,
                },
            ),
        ] {
            let mut s = DevelopSettings {
                process_version: ProcessVersion::V2,
                v2_minor: rpe_core::V2Minor::LATEST,
                profile: Profile::Linear,
                edge_demosaic: true,
                exposure,
                white_balance,
                color_nr: 0.,
                sharpen: Sharpen {
                    amount: 0.,
                    ..Default::default()
                },
                ..Default::default()
            };
            s.set_adaptive_tone(true);
            let full = |edit: &DevelopSettings| {
                cpu.render(&raw, edit, &RenderParams::full()).unwrap().image
            };
            let base = full(&s);
            s.highlights = -100.;
            let recovered = full(&s);
            assert_ne!(base.rgba, recovered.rgba);
            s.highlights = 0.;
            s.masks.push(gradient.clone());
            let masked = full(&s);
            for y in 0..H {
                for x in 0..W {
                    for c in 0..3 {
                        let i = (y * W + x) * 4 + c;
                        let (a, b, v) = (base.rgba[i], recovered.rgba[i], masked.rgba[i]);
                        let expected = if x < 49 {
                            a
                        } else if x > 70 {
                            b
                        } else {
                            v.clamp(a.min(b), a.max(b))
                        };
                        assert!(
                            v.abs_diff(expected) <= 1,
                            "{pattern} {x},{y} {c}: {a}/{v}/{b}"
                        );
                    }
                }
            }
            let window = (37, 33, 45, 27);
            let params = viewport::params(&raw, &s, window).unwrap();
            let head = cpu
                .working_image_for_settings(&raw, &params, &s, None)
                .unwrap();
            let cropped = viewport::render_checked(&cpu, &head, &raw, &s, window, None)
                .unwrap()
                .unwrap();
            for row in 0..cropped.height {
                let start = ((row + window.1) * W + window.0) * 4;
                let stride = window.2 * 4;
                assert_eq!(
                    &masked.rgba[start..start + stride],
                    &cropped.rgba[row * stride..(row + 1) * stride]
                );
            }
        }
    }
}
