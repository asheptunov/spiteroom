//! Full render regressions for #514. The synthetic camera matrix makes errors
//! in extrapolated reds especially visible in the green display channel.
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, test_support::XTRANS, AdaptiveToneVersion as Revision, CpuRenderer, DecodedRaw,
    DevelopSettings, RenderParams, Renderer,
};

const SIDE: usize = 144;
const MID: usize = SIDE / 2;
const WHITE: u16 = 16383;
const V9: Revision = Revision::LocalContrastV9;
type Rgb = [f32; 3];

fn capture(pattern: &str, white: u16, wb: Rgb, scene: impl Fn(usize, usize) -> Rgb) -> DecodedRaw {
    let period = if pattern == XTRANS { 6 } else { 2 };
    let matrix = [[1.9, -0.7, -0.2], [-0.4, 1.5, -0.1], [-0.1, -0.35, 1.45]];
    let camera = color::mat3_mul(
        &color::invert3(&matrix).unwrap(),
        &color::invert3(&color::SRGB_TO_XYZ_D65).unwrap(),
    );
    let metadata = serde_json::from_value(serde_json::json!({
        "make": "Synthetic", "model": "Highlight continuity", "orientation": "Normal",
        "width": SIDE, "height": SIDE, "cfa_pattern": pattern, "iso": 100,
        "white_level": white, "bits_per_sample": 16, "color_matrix": camera,
        "black_levels": vec![0.; period * period], "wb_coeffs": [wb[0], wb[1], wb[2], 1.]
    }))
    .unwrap();
    let samples = (0..SIDE * SIDE)
        .map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let channel = match pattern.as_bytes()[y % period * period + x % period] {
                b'R' => 0,
                b'G' => 1,
                b'B' => 2,
                _ => unreachable!(),
            };
            (scene(x, y)[channel].clamp(0., 1.) * f32::from(white)).round() as u16
        })
        .collect();
    DecodedRaw {
        width: SIDE,
        height: SIDE,
        metadata,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn edit(version: Revision, highlights: f32) -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    assert!(plain_v2(&mut settings));
    settings.set_adaptive_tone(true);
    settings.adaptive_tone_version = version;
    settings.highlights = highlights;
    settings
}

fn render(raw: &DecodedRaw, settings: &DevelopSettings, downsample: usize) -> Vec<u8> {
    let params = RenderParams {
        downsample,
        region: None,
    };
    let image = CpuRenderer::default()
        .render(raw, settings, &params)
        .unwrap()
        .image;
    assert_eq!(image.rgba.len(), 4 * (SIDE / downsample).pow(2));
    image.rgba
}

fn assert_delta(a: &[u8], b: &[u8], limit: u8, label: &str) {
    assert_eq!(a.len(), b.len());
    let (index, peak) = a
        .iter()
        .zip(b)
        .enumerate()
        .map(|(i, (x, y))| (i, x.abs_diff(*y)))
        .max_by_key(|&(_, d)| d)
        .unwrap();
    assert!(
        peak <= limit,
        "{label} at pixel {} channel {} changed {} to {} (limit {limit})",
        index / 4,
        index % 4,
        a[index],
        b[index]
    );
}

fn check_one_code(pair: &[DecodedRaw; 2]) {
    let [a, b] = pair;
    let peak = a
        .samples
        .iter()
        .zip(&b.samples)
        .map(|(x, y)| x.abs_diff(*y))
        .max();
    assert_eq!(
        peak,
        Some(1),
        "the two mosaics must differ by one sensor code"
    );
}

#[test]
fn crossing_the_ratio_limit_or_losing_green_no_longer_changes_the_surrounding_hue() {
    for pattern in ["RGGB", XTRANS] {
        for (wb, highlights) in [([1.; 3], -75.), ([2., 1., 2.], -50.)] {
            let pair = [0., 1.].map(|step| {
                let w = f32::from(WHITE);
                let (patch, background) = if wb[0] == 1. {
                    ([1., 0.8, 0.4], [0.9, (3276. + step) / w, 0.1])
                } else {
                    ([1., (16382. + step) / w, 0.5], [0.9, 0.4, 0.15])
                };
                capture(pattern, WHITE, wb, |x, y| {
                    if (54..90).contains(&x) && (54..90).contains(&y) {
                        patch
                    } else {
                        background
                    }
                })
            });
            check_one_code(&pair);
            let frames = |version, amount| {
                let settings = edit(version, amount);
                pair.each_ref().map(|raw| render(raw, &settings, 1))
            };
            // The issue is observable at the center on both earlier versions.
            // Leave the default Color and sharpening active in these repros.
            let green = 4 * (MID * SIDE + MID) + 1;
            for version in [Revision::LocalContrastV7, Revision::LocalContrastV8] {
                let mut old = edit(version, highlights);
                old.v2_minor = rpe_core::V2Minor::V2_1;
                let [a, b] = pair.each_ref().map(|raw| render(raw, &old, 1));
                assert!(
                    a[green] > 220 && b[green] < 5,
                    "{version:?} {pattern} {highlights} went {} to {}",
                    a[green],
                    b[green]
                );
            }
            let [a, b] = frames(V9, highlights);
            assert_delta(&a, &b, 2, pattern);
            assert!(
                a[green] > 220 && b[green] > 220,
                "both versions of the patch must stay bright"
            );
            let [zero, other] = frames(V9, 0.);
            assert_delta(&zero, &other, 2, pattern);
            assert!(
                a[green].abs_diff(zero[green]) > 2,
                "recovery must respond to Highlights"
            );
        }
    }
}

#[test]
fn moving_the_nearest_donor_and_clipping_a_checkerboard_are_continuous() {
    for pattern in ["RGGB", XTRANS] {
        for (white, ds) in [(1023, 1), (4095, 6)] {
            let mut settings = edit(V9, -100.);
            settings.sharpen.amount = 0.;
            settings.color_nr = 0.;
            for case in ["distance", "checkerboard", "last channel"] {
                let wb = if case == "checkerboard" {
                    [2., 1., 2.]
                } else {
                    [1.; 3]
                };
                let pair = [white - 1, white].map(|code| {
                    let v = f32::from(code) / f32::from(white);
                    capture(pattern, white, wb, |x, y| {
                        if (54..90).contains(&x) && (54..90).contains(&y) {
                            match case {
                                "checkerboard" => {
                                    [1., if (x + y / 2).is_multiple_of(2) { v } else { 1. }, 0.5]
                                }
                                "last channel" => [1., 1., v],
                                _ => [1., 0.8, 0.4],
                            }
                        } else if case == "distance" {
                            // As the inner ring clips, only the outer ring remains measurable.
                            if x.abs_diff(MID).max(y.abs_diff(MID)) < 26 {
                                [v, 0.7, 0.33]
                            } else {
                                [0.9, 0.4, 0.2]
                            }
                        } else {
                            [0.9, 0.4, 0.15]
                        }
                    })
                });
                check_one_code(&pair);
                let [a, b] = pair.each_ref().map(|raw| render(raw, &settings, ds));
                assert_delta(&a, &b, 2, case);
            }
        }
    }
}

// The second exposure sees the complete ramp below sensor white. Equalize
// the exposures in Develop, before the camera and display transforms.
fn exposures(pattern: &str, wb: Rgb, scene: impl Fn(usize, usize) -> Rgb) -> [Vec<u8>; 2] {
    [(1., -2.), (0.25, 0.)].map(|(scale, ev)| {
        let raw = capture(pattern, WHITE, wb, |x, y| scene(x, y).map(|v| v * scale));
        let mut settings = edit(V9, -100.);
        // V2.2 measures the whole photo, so clipped samples move its pivot.
        settings.v2_minor = rpe_core::V2Minor::V2_1;
        settings.exposure = ev;
        settings.sharpen.amount = 0.;
        settings.color_nr = 0.;
        render(&raw, &settings, 1)
    })
}

#[test]
fn smooth_colored_ramps_recover_one_and_two_channels_against_a_lower_exposure() {
    for pattern in ["RGGB", XTRANS] {
        for (tint, wb) in [
            ([1., 0.5, 0.25], [1.; 3]),
            ([0.5, 1., 0.375], [1.; 3]),
            ([1., 0.91, 0.6], [1.; 3]),
            ([1., 0.6, 0.91], [1.85, 1., 2.05]),
        ] {
            let [actual, reference] = exposures(pattern, wb, |x, y| {
                let r = (x as f32 - 72.15).abs().max((y as f32 - 71.75).abs());
                let u = ((r - 10.) / 18.).clamp(0., 1.);
                tint.map(|t| t * (1.6 + (0.75 - 1.6) * u))
            });
            // Maximum absolute error over the plateau, plus a separate bound
            // on the average error around its transition to unclipped color.
            let mut sum = 0usize;
            let mut count = 0;
            for i in 0..SIDE * SIDE {
                let radius = (i % SIDE).abs_diff(MID).max((i / SIDE).abs_diff(MID));
                for c in 0..3 {
                    let j = 4 * i + c;
                    let gap = actual[j].abs_diff(reference[j]);
                    if radius < 6 {
                        assert!(
                            gap <= 2,
                            "{pattern} {tint:?} center channel {c} error {gap}"
                        );
                    }
                    if radius < 38 {
                        sum += usize::from(gap);
                        count += 1;
                    }
                }
            }
            assert!(sum < count, "{pattern} {tint:?} mean error {sum}/{count}");
        }
    }
}

#[test]
fn unrelated_adjacent_colors_do_not_supply_a_missing_channel() {
    // The red sample reaches white but never exceeds it. The green and blue
    // ratios alone cannot justify extrapolating red across these hue edges.
    for pattern in ["RGGB", XTRANS] {
        for offset in [0, 5] {
            let [actual, reference] = exposures(pattern, [1.; 3], |x, y| {
                let r = x.abs_diff(68 + offset).max(y.abs_diff(MID));
                if r >= 24 {
                    [0.9, 0.4, 0.2]
                } else if r < 13 {
                    [1., 0.8, 0.4]
                } else {
                    [1., 0.5, 0.43]
                }
            });
            assert_delta(&actual, &reference, 2, pattern);
        }
    }
}

#[test]
fn the_last_surviving_channel_crosses_white_smoothly_on_a_moving_ramp() {
    for pattern in ["RGGB", XTRANS] {
        let mut settings = edit(V9, -100.);
        settings.exposure = -2.;
        let mut last: Option<Vec<u8>> = None;
        for code in 1020..=1025 {
            let power = (code as f32 / 1023.) / 0.6;
            let raw = capture(pattern, 1023, [1.85, 1., 2.05], |x, y| {
                let d = ((x.abs_diff(MID).max(y.abs_diff(MID)) as f32 - 10.) / 18.).clamp(0., 1.);
                let level = power + (0.75 - power) * d;
                [level, level * 0.6, level * 0.91]
            });
            let current = render(&raw, &settings, 1);
            if let Some(previous) = &last {
                assert_delta(previous, &current, 2, pattern);
            }
            last = Some(current);
        }
    }
}

#[test]
fn standard_sharpening_keeps_a_single_code_step_smooth_near_white() {
    // The pixels near the middle of this ramp used to round twice. The
    // first pair moved green at (83, 80) from 122 to 125 on Bayer.
    for (pattern, white, code) in [
        ("RGGB", 1023, 898),
        (XTRANS, 1023, 898),
        ("RGGB", 4095, 4015),
        (XTRANS, 4095, 4016),
    ] {
        let pair = [code - 1, code].map(|step| {
            let power = (step as f32 / f32::from(white)) / 0.6;
            capture(pattern, white, [1.85, 1., 2.05], |x, y| {
                let d = ((x.abs_diff(MID).max(y.abs_diff(MID)) as f32 - 10.) / 18.).clamp(0., 1.);
                let level = power + (0.75 - power) * d;
                [level, level * 0.6, level * 0.91]
            })
        });
        check_one_code(&pair);
        let mut s = edit(V9, -100.);
        s.exposure = -2.;
        let mut saved = s.clone();
        // This positive control predates both the rounding correction
        // and the X-Trans sampling change.
        saved.smooth_low_bit_edges = false;
        saved.balance_xtrans_guide = false;
        saved.smooth_halo_guard = false;
        saved.v2_minor = rpe_core::V2Minor::V2_1;
        let json = saved.to_json().unwrap();
        assert!(!json.contains("smooth_low_bit_edges"));
        let mut old = DevelopSettings::from_json(&json).unwrap();
        assert!(!plain_v2(&mut old));
        let [a, b] = pair.each_ref().map(|raw| render(raw, &old, 1));
        assert_eq!(a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y)).max(), Some(3));
        for balanced in [false, true] {
            s.balance_xtrans_guide = balanced;
            for (color, amount) in [(25., 40.), (0., 40.), (25., 0.), (0., 0.)] {
                s.color_nr = color;
                s.sharpen.amount = amount;
                let [a, b] = pair.each_ref().map(|raw| render(raw, &s, 1));
                assert_delta(&a, &b, 2, pattern);
            }
        }
    }
}

#[test]
fn one_code_does_not_switch_the_color_correction_at_a_bright_edge() {
    let yellow = [1., 0.91, 0.6];
    for (pattern, white, code, wb, tint, common_cap) in [
        ("RGGB", 1023, 946, [2., 1., 2.], yellow, true),
        ("RGGB", 4095, 4010, [1.85, 1., 2.05], yellow, false),
        (XTRANS, 1023, 897, [2., 1., 2.], [1., 0.84, 0.77], false),
    ] {
        let pair = [code - 1, code].map(|step| {
            let cap = step as f32 / f32::from(white);
            let power = if common_cap { 1.8 } else { cap / tint[2] };
            capture(pattern, white, wb, |x, y| {
                let d = ((x.abs_diff(MID).max(y.abs_diff(MID)) as f32 - 10.) / 18.).clamp(0., 1.);
                let level = power + (0.75 - power) * d;
                tint.map(|t| {
                    if common_cap {
                        (t * level).min(cap)
                    } else {
                        t * level
                    }
                })
            })
        });
        // A common cap moves a single sensor code. Scaling the whole
        // gradient by one code of the last channel can move red by two.
        if common_cap {
            check_one_code(&pair);
        }
        let mut s = edit(V9, -100.);
        s.exposure = -2.;
        if common_cap {
            let mut old = s.clone();
            old.smooth_low_bit_edges = false;
            old.smooth_halo_guard = false;
            old.sharpen.amount = 0.;
            let [a, b] = pair.each_ref().map(|raw| render(raw, &old, 1));
            assert!(a.iter().zip(b).any(|(x, y)| x.abs_diff(y) > 2));
        }
        for amount in [0., 40.] {
            s.sharpen.amount = amount;
            let [a, b] = pair.each_ref().map(|raw| render(raw, &s, 1));
            assert_delta(&a, &b, 2, pattern);
        }
    }
}

#[test]
fn high_bit_captures_keep_the_previous_color_and_sharpening() {
    for pattern in ["RGGB", XTRANS] {
        let raw = capture(pattern, 16383, [2., 1., 2.], |x, y| {
            let v = (x + y) as f32 / SIDE as f32;
            [v, v * 0.84, v * 0.77]
        });
        let mut s = edit(V9, -100.);
        s.exposure = -2.;
        let mut old = s.clone();
        old.smooth_low_bit_edges = false;
        for scale in [1, 2] {
            assert_delta(
                &render(&raw, &s, scale),
                &render(&raw, &old, scale),
                0,
                pattern,
            );
        }
    }
}
