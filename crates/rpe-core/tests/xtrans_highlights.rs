//! Synthetic continuous near-white CFA ramps. All values generated here.
use rpe_core::{
    color, test_support::XTRANS, AdaptiveToneVersion as Rev, CpuRenderer, DecodedRaw,
    DevelopSettings, ProcessVersion, Profile, RenderParams, RenderedImage, Renderer, Sharpen,
};

const W: usize = 1152;
const H: usize = 72;
type Rgb = [f32; 3];

fn raw(wb: Rgb, steps: u16, signal: impl Fn(usize, usize) -> Rgb) -> DecodedRaw {
    let metadata = serde_json::from_value(serde_json::json!({
       "make":"Synthetic","model":"Ramps","orientation":"Normal","width":W,"height":H,
       "cfa_pattern": XTRANS, "bits_per_sample":14,
       "white_level": steps+64, "black_levels": ([64.;4]),
       "wb_coeffs": [wb[0],wb[1],wb[2],1.],
       "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..W * H)
        .map(|idx| {
            let (x, y) = (idx % W, idx / W);
            let c = match XTRANS.as_bytes()[y % 6 * 6 + x % 6] {
                b'R' => 0,
                b'G' => 1,
                _ => 2,
            };
            64 + (signal(x, y)[c].min(1.) * steps as f32).round() as u16
        })
        .collect();
    DecodedRaw {
        width: W,
        height: H,
        metadata,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn edit(revision: Rev) -> DevelopSettings {
    DevelopSettings {
        adaptive_tone: true,
        adaptive_tone_version: revision,
        highlights: -100.,
        profile: Profile::Linear,
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        // Keeps the recovered light below display white. The Linear profile has
        // a step there, which would hide what these tests measure.
        exposure: -2.0,
        color_nr: 0.,
        luma_nr: 0.,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ceiling {
    Exact,
    Below,
    Mixed,
    RedOnly,
    Low,
}

fn ramp(wb: Rgb, steps: u16, style: Ceiling) -> DecodedRaw {
    raw(wb, steps, |x, y| {
        let t = 2.35 - 1.70 * x as f32 / W as f32;
        let cap = match style {
            Ceiling::Exact => [1.; 3],
            Ceiling::Below => [0.992, 0.997, 0.990],
            Ceiling::Mixed => {
                if (x + 3 * y).is_multiple_of(5) {
                    [1.; 3]
                } else {
                    [0.995, 0.998, 0.991]
                }
            }
            Ceiling::RedOnly => [1., 0.9995, 0.991],
            Ceiling::Low => [0.975; 3],
        };
        std::array::from_fn(|i| (t / wb[i]).min(cap[i]))
    })
}

#[derive(Debug)]
struct RampStats {
    jump: i32,
    chroma: i32,
    backward: i32,
}

fn stats(img: &RenderedImage) -> RampStats {
    let mut jump = 0;
    let mut chroma = 0;
    let mut backward = 0;
    for y in 2..img.height - 2 {
        let mut previous: Option<[i32; 3]> = None;
        for x in 2..img.width - 2 {
            let pos = (y * img.width + x) * 4;
            let [r, g, b] = std::array::from_fn(|i| img.rgba[pos + i] as i32);
            let span = r.max(g).max(b) - r.min(g).min(b);
            chroma = chroma.max(span);
            if let Some([r0, g0, b0]) = previous {
                for (a, b) in [(r0, r), (g0, g), (b0, b)] {
                    jump = jump.max(i32::abs(b - a));
                    backward = backward.max(b - a);
                }
            }
            previous = Some([r, g, b]);
        }
    }
    RampStats {
        jump,
        chroma,
        backward,
    }
}

#[test]
fn as_shot_neutrals_stay_continuous_across_quantized_sensor_ceilings() {
    let cpu = CpuRenderer::default();
    for (style, steps, wb) in [
        (Ceiling::Exact, 4096, [2., 1., 2.]),
        (Ceiling::Below, 4096, [1.85, 1., 2.05]),
        (Ceiling::Mixed, 1024, [1.85, 1., 2.05]),
        (Ceiling::RedOnly, 15360, [1.85, 1., 2.05]),
        (Ceiling::Low, 1024, [2., 1., 2.]),
        (Ceiling::Below, 256, [2.25, 1., 1.47]),
    ] {
        let plate = ramp(wb, steps, style);
        for ds in [1, 2, 3, 5, 6, 8] {
            let mut a = edit(Rev::LocalContrast);
            let mut b = edit(Rev::LocalContrastV3);
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            if steps == 15360 {
                a.edge_demosaic = true;
                b.edge_demosaic = true;
            }
            let head = cpu
                .working_image_for_settings(&plate, &p, &b, None)
                .unwrap();
            let orig = cpu.render_working(&head, &plate, &a, None).unwrap();
            let candidate = cpu.render_working(&head, &plate, &b, None).unwrap();
            let prior = stats(&orig);
            let now = stats(&candidate);
            assert!(
                now.jump <= 2 && now.backward <= 1,
                "{style:?} 1/{ds} {now:?}"
            );
            assert!(
                now.chroma <= if style == Ceiling::Low { 6 } else { 2 },
                "{style:?} 1/{ds} {now:?}"
            );
            assert!(prior.chroma > 45);
            assert_eq!(cpu.render_working(&head, &plate, &a, None).unwrap(), orig);
        }
    }
}

fn assert_masked_recovery_matches_native_window(style: Ceiling) {
    use rpe_core::{render::viewport, Mask, MaskGeometry};
    let cpu = CpuRenderer::default();
    let plate = ramp([1.85, 1., 2.05], 4096, style);
    let mut current = DevelopSettings {
        profile: Profile::Linear,
        exposure: -1.,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(current.upgrade_process());
    current.set_adaptive_tone(true);
    for (mut s, edge) in [edit(Rev::LocalContrastV3), current]
        .into_iter()
        .flat_map(|s| [(s.clone(), false), (s, true)])
    {
        s.edge_demosaic = edge;
        s.highlights = 0.;
        s.color_nr = 25.;
        s.luma_nr = 35.;
        let mut mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.3, 0.5],
            end: [0.5, 0.5],
        });
        mask.adjustments.highlights = -100.;
        s.masks.push(mask);
        let full = cpu.render(&plate, &s, &RenderParams::full()).unwrap().image;
        // Before and beyond the feather band, the masked output must
        // match the corresponding global slider settings.
        let mut global = s.clone();
        global.masks.clear();
        for (highlights, x) in [(0., W / 5), (-100., 3 * W / 5)] {
            global.highlights = highlights;
            let expected = cpu
                .render(&plate, &global, &RenderParams::full())
                .unwrap()
                .image;
            let k = (W * (H / 2) + x) * 4;
            assert_eq!(&full.rgba[k..k + 3], &expected.rgba[k..k + 3]);
        }
        let window = (281, 13, 439, 41);
        let params = viewport::params(&plate, &s, window).unwrap();
        let head = cpu
            .working_image_for_settings(&plate, &params, &s, None)
            .unwrap();
        let roi = viewport::render_checked(&cpu, &head, &plate, &s, window, None)
            .unwrap()
            .unwrap();
        for row in 0..roi.height {
            let k = ((row + window.1) * W + window.0) * 4;
            let n = roi.width * 4;
            assert_eq!(&full.rgba[k..k + n], &roi.rgba[row * n..(row + 1) * n]);
        }
    }
}

#[test]
fn masked_recovery_matches_native_window_exact_ceiling() {
    assert_masked_recovery_matches_native_window(Ceiling::Exact);
}

#[test]
fn masked_recovery_matches_native_window_mixed_ceiling() {
    assert_masked_recovery_matches_native_window(Ceiling::Mixed);
}

#[test]
fn masked_recovery_matches_native_window_red_only_ceiling() {
    assert_masked_recovery_matches_native_window(Ceiling::RedOnly);
}

#[test]
fn genuinely_saturated_colors_and_dark_channels_remain_unchanged() {
    let cpu = CpuRenderer::default();
    for rgb in [
        [1., 0.12, 0.06],
        [0.25, 1., 0.4],
        [1., 0.42, 1.],
        [0.1, 1., 1.],
        [1., 1., 0.3],
        [0.9, 0.87, 0.85],
        [1., 0.88, 1.],
        [0.40, 0.999, 0.83],
    ] {
        let plate = raw([1.85, 1., 2.05], 4096, |_, _| rgb);
        for ds in [1, 5] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu.working_image(&plate, &p, None).unwrap();
            let a = cpu
                .render_working(&head, &plate, &edit(Rev::LocalContrast), None)
                .unwrap();
            let b = cpu
                .render_working(&head, &plate, &edit(Rev::LocalContrastV3), None)
                .unwrap();
            assert!(a == b, "genuine {rgb:?} changed at 1/{ds}");
        }
    }
}

#[test]
fn red_and_blue_roll_off_independently_while_green_stays_saturated() {
    let cpu = CpuRenderer::default();
    for wb in [[2., 1., 2.], [1.85, 1., 2.05], [2.4, 1., 1.5]] {
        for variant in 0..4 {
            let plate = raw(wb, 4096, |x, y| {
                let t = x as f32 / (W - 1) as f32;
                let g = if variant == 0 || x % 6 == 3 {
                    1.
                } else {
                    0.998
                };
                let r = (1.08 - 0.70 * t).min(if variant == 1 || y % 6 == 2 {
                    1.
                } else {
                    0.998
                });
                let b = (1.15 - 0.78 * t).min(if variant == 3 { 1. } else { 0.992 });
                [r, g, b]
            });
            for ds in [1, 3, 6] {
                let p = RenderParams {
                    downsample: ds,
                    region: None,
                };
                let head = cpu.working_image(&plate, &p, None).unwrap();
                let b = cpu
                    .render_working(&head, &plate, &edit(Rev::LocalContrastV3), None)
                    .unwrap();
                assert!(
                    stats(&b).jump <= 3,
                    "{wb:?} {variant} 1/{ds} {:?}",
                    stats(&b)
                );
            }
        }
    }
}

#[test]
fn odd_active_edges_ignore_black_margins_even_below_white() {
    let cpu = CpuRenderer::default();
    for style in 0..3 {
        let mut plate = raw([2., 1., 1.5], 4096, |x, y| {
            if (3..1144).contains(&x) && (5..66).contains(&y) {
                [if style == 1 { 0.995 } else { 1. }; 3]
            } else {
                [if style == 2 { 1. } else { 0. }; 3]
            }
        });
        plate.metadata.crop_area = Some([3, 5, 1141, 61]);
        for ds in [1, 2, 3, 6, 8] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu.working_image(&plate, &p, None).unwrap();
            let candidate = cpu
                .render_working(&head, &plate, &edit(Rev::LocalContrastV3), None)
                .unwrap();
            let edge = |im: &RenderedImage| {
                let refpix = &im.rgba[(im.height / 2 * im.width + im.width / 2) * 4..][..3];
                let cast = im
                    .rgba
                    .chunks_exact(4)
                    .map(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]))
                    .max()
                    .unwrap();
                let luma = im
                    .rgba
                    .chunks_exact(4)
                    .map(|p| p[1].abs_diff(refpix[1]))
                    .max()
                    .unwrap();
                (cast, luma)
            };
            assert_eq!(edge(&candidate), (0, 0), "{style} {ds}");
        }
    }
}

#[test]
fn trusted_donors_take_priority_over_the_neutral_bound() {
    let cpu = CpuRenderer::default();
    for wb in [[1.; 3], [1.85, 1., 2.05]] {
        for color in [
            [1.5, 0.625, 0.5],
            [1.5, 1.125, 0.625],
            [0.25, 1.25, 1.5],
            [1.0, 1.3, 0.9],
        ] {
            let plate = raw(wb, 4096, |x, y| {
                if (552..600).contains(&x) && (12..60).contains(&y) {
                    color
                } else {
                    color.map(|v| v * 0.5)
                }
            });
            let head = cpu
                .working_image(&plate, &RenderParams::full(), None)
                .unwrap();
            let plan =
                rpe_core::render::highlight_recovery::Plan::build(&head, &plate, None).unwrap();
            let center = head.camera_rgb()[W * 36 + 576];
            let repaired = plan.apply(576, 36, center);
            assert!(repaired
                .into_iter()
                .zip(color)
                .all(|(actual, target)| (actual - target).abs() < 0.001));
            let prior = cpu
                .render_working(&head, &plate, &edit(Rev::LocalContrast), None)
                .unwrap();
            let candidate = cpu
                .render_working(&head, &plate, &edit(Rev::LocalContrastV3), None)
                .unwrap();
            let k = (W * 36 + 576) * 4;
            assert_eq!(&prior.rgba[k..k + 3], &candidate.rgba[k..k + 3]);
        }
    }
}

#[test]
fn only_new_negative_highlights_use_the_new_bound() {
    let cpu = CpuRenderer::default();
    let plate = ramp([1.85, 1., 2.05], 4096, Ceiling::Below);
    let p = RenderParams {
        downsample: 6,
        region: None,
    };
    let head = cpu.working_image(&plate, &p, None).unwrap();
    let render = |s: &DevelopSettings| cpu.render_working(&head, &plate, s, None).unwrap();

    let prior = edit(Rev::LocalContrast);
    let mut loaded = DevelopSettings::from_json(&prior.to_json().unwrap()).unwrap();
    loaded.set_adaptive_tone(true);
    assert_eq!(loaded, prior);
    loaded.exposure -= 0.25;
    assert_eq!(loaded.adaptive_tone_version, Rev::LocalContrast);
    assert!(stats(&render(&loaded)).chroma > 45);
    loaded.exposure = prior.exposure;
    let before = render(&loaded);
    loaded.set_adaptive_tone(false);
    assert_eq!(loaded.adaptive_tone_version, Rev::Global);
    loaded.set_adaptive_tone(true);
    assert_eq!(loaded.adaptive_tone_version, Rev::LocalContrastV13);
    assert!(stats(&render(&loaded)).chroma <= 2);
    assert!(stats(&before).chroma > 45);
    assert_eq!(render(&prior), before);
    for h in [0., 50., 100.] {
        loaded.highlights = h;
        let mut old = prior.clone();
        old.highlights = h;
        assert_eq!(render(&old), render(&loaded));
    }
}

// Deterministic sensor noise changes CFA phase with both coordinates.
fn noise(x: usize, y: usize) -> f32 {
    let (x, y) = (x as u64, y as u64);
    let n = x * 1_093_543 + y * 19_341 + x * y * 67_237 + x * x * 268_997 + y * y * 396_023;
    (n % 811) as f32 / 405. - 1.
}

fn middle_jump(image: &RenderedImage, ds: usize) -> u8 {
    // Exclude the actual transition to intact donor rows.
    (22 / ds..48 / ds)
        .flat_map(|y| {
            (14 / ds..(W - 14) / ds).map(move |x| {
                let k = (y * image.width + x) * 4;
                (0..3)
                    .map(|c| image.rgba[k + c].abs_diff(image.rgba[k + c + 4]))
                    .max()
                    .unwrap()
            })
        })
        .max()
        .unwrap()
}

#[test]
fn noisy_sky_keeps_small_steps_through_the_shoulder() {
    let cpu = CpuRenderer::default();
    for (amplitude, limit) in [(0.02, 4), (0.04, 8)] {
        let plate = raw([1.85, 1., 2.05], 15360, |x, y| {
            [0.96, 0.95 + amplitude * noise(x, y), 0.97]
        });
        for ds in [1, 2, 3, 4, 5, 6, 9] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let out = cpu
                .render(&plate, &edit(Rev::LocalContrastV3), &p)
                .unwrap()
                .image;
            let jump = middle_jump(&out, ds);
            assert!(jump <= limit, "noise {amplitude} at 1/{ds}: {jump}");
        }
    }
}

#[test]
fn intermittent_exact_clips_do_not_flip_between_donors_and_a_cast() {
    let cpu = CpuRenderer::default();
    for (stripe, donor) in [
        ([0.96, 1., 0.98], [0.48, 0.515, 0.49]),
        ([1., 0.98, 1.], [0.518, 0.49, 0.519]),
        ([0.66, 1., 0.67], [0.33, 0.515, 0.335]),
        ([0.90, 1., 0.90], [0.45, 0.65, 0.45]),
        ([0.92, 1., 0.92], [0.47, 0.515, 0.47]),
    ] {
        let plate = raw([1.85, 1., 2.05], 15360, |x, y| {
            if !(12..60).contains(&y) {
                return donor;
            }
            let ceiling = if x % 24 < 12 { 1. } else { 0.999 };
            stripe.map(|v| {
                if v == 1. {
                    ceiling
                } else if v == 0.92 {
                    v + 0.02 * noise(x, y)
                } else {
                    v
                }
            })
        });
        for ds in [1, 2, 3, 4, 5, 6, 9] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu.working_image(&plate, &p, None).unwrap();
            let render = |revision| {
                cpu.render_working(&head, &plate, &edit(revision), None)
                    .unwrap()
            };
            let before = render(Rev::LocalContrast);
            let out = render(Rev::LocalContrastV3);
            assert_eq!(render(Rev::LocalContrast), before);
            let jump = middle_jump(&out, ds);
            assert!(jump <= 4, "{stripe:?} at 1/{ds}: {jump}");
            if stripe[0] == 0.90 && ds == 1 {
                // A strong colored donor still controls the exactly clipped
                // strip. Its neighbor just below white should match it.
                let k = (W * 36 + 53) * 4;
                assert_eq!(&before.rgba[k..k + 3], &out.rgba[k..k + 3]);
            }
        }
    }
}

#[test]
fn near_white_outliers_are_isolated_from_real_lines_across_cfa_phases() {
    let cpu = CpuRenderer::default();
    // X-Trans row four is GGRGGB. Include sites at both edges of a
    // 6x6 cell, so an overlapping demosaic window can cross the boundary.
    for (start, end) in [(14, 15), (17, 18), (13, 14), (12, 14)] {
        let plate = raw([1.85, 1., 2.05], 15360, |x, y| {
            if (start..end).contains(&(x % 48)) && y % 24 == 10 {
                [0.; 3]
            } else {
                [0.999, 0.998, 0.996]
            }
        });
        for ds in [1, 2, 3, 4, 5, 6, 9] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let image = cpu
                .render(&plate, &edit(Rev::LocalContrastV3), &p)
                .unwrap()
                .image;
            let jump = middle_jump(&image, ds);
            assert!(jump <= 3, "sites {start}..{end} at 1/{ds}: {jump}");
        }
    }
    // A run on the same CFA phase has dark neighbors. A genuine thin
    // feature through a bright patch must not be filled with white.
    let line = raw([1.85, 1., 2.05], 15360, |x, _| {
        if x % 48 == 14 {
            [0.; 3]
        } else {
            [0.999, 0.998, 0.996]
        }
    });
    for ds in [1, 3, 6] {
        let p = RenderParams {
            downsample: ds,
            region: None,
        };
        let image = cpu
            .render(&line, &edit(Rev::LocalContrastV3), &p)
            .unwrap()
            .image;
        assert!(middle_jump(&image, ds) > 10);
    }
}

#[test]
fn stronger_intact_donors_never_darken_the_recovered_channel() {
    let cpu = CpuRenderer::default();
    // Include donors which approach the saturation shoulder themselves.
    for (ceiling, reference, start, span) in [
        (1., 0.4375, 0.5, 0.23),
        (0.999, 0.4375, 0.5, 0.23),
        (1., 0.62, 0.71, 0.26),
    ] {
        let plate = raw([1.85, 1., 2.05], 15360, |x, y| {
            if (12..60).contains(&y) {
                [0.875, ceiling, 0.875]
            } else {
                [reference, start + span * x as f32 / W as f32, reference]
            }
        });
        for ds in [1, 2, 3, 4, 5, 6, 9] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let out = cpu
                .render(&plate, &edit(Rev::LocalContrastV3), &p)
                .unwrap()
                .image;
            let row = out.height / 2 * out.width;
            let green: Vec<_> = (40 / ds..(W - 40) / ds)
                .map(|x| out.rgba[(row + x) * 4 + 1])
                .collect();
            assert!(
                green.windows(2).all(|v| v[0].abs_diff(v[1]) <= 1),
                "1/{ds} {ceiling} {reference}"
            );
            assert!(green[green.len() - 1] > green[0] + 10, "1/{ds} {ceiling}");
        }
    }
}

#[path = "xtrans_highlights/donors.rs"]
mod donors;

#[path = "xtrans_highlights/noise.rs"]
mod filtered;
