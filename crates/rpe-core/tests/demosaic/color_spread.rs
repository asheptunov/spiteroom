//! How far can Color spread a cast onto a neutral surface? (#507)
//! Measure beyond the immediate demosaic footprint, in display RGB codes.

use super::*;
use rpe_core::RenderedImage;

fn distance(x: usize, y: usize) -> f32 {
    x as f32 - W as f32 / 2. + 0.1 * (y as f32 - H as f32 / 2.)
}

fn chart(pattern: &str, sample: impl Fn(usize, usize) -> Rgb) -> DecodedRaw {
    let mut raw = mosaic(pattern, sample);
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(8000);
    raw
}

fn measure<T>(
    raw: &DecodedRaw,
    fine: bool,
    amounts: [f32; 3],
    score: impl Fn(&RenderedImage) -> T,
) -> [T; 3] {
    let cpu = CpuRenderer::default();
    let mut edit = selected();
    edit.edge_demosaic = fine;
    edit.sharpen.amount = 0.;
    edit.luma_nr = 80.;
    let head = cpu
        .working_image_for_settings(raw, &RenderParams::full(), &edit, None)
        .unwrap();
    amounts.map(|amount| {
        edit.color_nr = amount;
        score(&cpu.render_working(&head, raw, &edit, None).unwrap())
    })
}

fn red_minus_blue(image: &RenderedImage, x: usize, y: usize) -> f32 {
    let i = 4 * (y * image.width + x);
    f32::from(image.rgba[i]) - f32::from(image.rgba[i + 2])
}

// Positive distances sample the true color. Keep the signed means separate
// across warm/cool steps and CFA phases, which can have opposite errors.
fn bands(image: &RenderedImage) -> [f32; 4] {
    [(-24., -8.), (-48., -24.), (-84., -48.), (48., 84.)].map(|(lo, hi)| {
        let mut sum = 0.;
        let mut count = 0.;
        for y in 12..H - 12 {
            for x in 0..W {
                if (lo..hi).contains(&distance(x, y)) {
                    sum += red_minus_blue(image, x, y);
                    count += 1.;
                }
            }
        }
        sum / count
    })
}

// Ratchet these ceilings down as edge rejection improves. Zero leakage is
// always valid. The separate source-color and noisy-flat checks keep a
// desaturated image or a disabled filter from passing as a fix.
fn check_edge(pattern: &str, bright: Rgb, sign: f32, limits: [[f32; 3]; 3]) {
    let raw = chart(pattern, |x, y| {
        if distance(x, y) < 0. {
            [0.022; 3]
        } else {
            bright
        }
    });
    let amounts = [25., 60., 100.];
    for fine in [false, true] {
        let scores = measure(&raw, fine, amounts, bands);
        for ((amount, values), bounds) in amounts.into_iter().zip(scores).zip(limits) {
            let context = format!(
                "{pattern} fine={fine} tint={sign} Color={amount} R-B at 8–24/24–48/48–84 px and source {values:.2?}"
            );
            println!("{context}");
            for (cast, limit) in values.into_iter().zip(bounds) {
                assert!(cast.abs() <= limit, "{context}, limits {bounds:?}");
            }
            if sign == 0. {
                assert!(values[3].abs() <= 2., "{context}, tinted bright gray");
            } else {
                assert!(values[3] * sign >= 20., "{context}, lost source color");
            }
        }
    }
}

#[test]
fn warm_and_cool_boundaries_limit_color_on_the_dark_side() {
    for pattern in ["RGGB", XTRANS] {
        for sign in [-1., 1.] {
            let tint = sign * 0.012;
            check_edge(
                pattern,
                [0.055 + tint, 0.055, 0.055 - tint],
                sign,
                // Color 25, 60 and 100, each ordered from nearest to farthest.
                [[3., 0.5, 0.5], [3., 1.75, 0.5], [3., 0.75, 2.]],
            );
        }
    }
}

#[test]
fn neutral_brightness_step_limits_both_bayer_phase_casts() {
    for pattern in ["RGGB", "BGGR"] {
        check_edge(
            pattern,
            [0.66; 3],
            0.,
            [[12., 0.75, 0.5], [2., 0.75, 0.5], [0.75, 0.75, 0.5]],
        );
    }
}

fn step(pattern: &str) -> DecodedRaw {
    chart(pattern, |x, y| {
        if distance(x, y) < 0. {
            [0.022; 3]
        } else {
            [0.067, 0.055, 0.043]
        }
    })
}

fn prior(edit: &DevelopSettings) -> DevelopSettings {
    let mut old = edit.clone();
    old.limit_color_spread = false;
    let saved = old.to_json().unwrap();
    assert!(!saved.contains("limit_color_spread"));
    DevelopSettings::from_json(&saved).unwrap()
}

#[test]
fn crossing_the_default_color_amount_keeps_small_steps() {
    for pattern in ["RGGB", XTRANS] {
        let raw = step(pattern);
        let frames = measure(&raw, true, [25., 26., 27.], |img| img.rgba.clone());
        for pair in frames.windows(2) {
            let peak = pair[0]
                .iter()
                .zip(&pair[1])
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(peak <= 2, "{pattern} largest channel step {peak}");
        }
    }
}

#[test]
fn cached_strong_color_and_smoothness_replay_both_revisions() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = step(pattern);
        let mut edit = selected();
        edit.color_nr = 100.;
        let full = RenderParams::full();
        let head = cpu
            .working_image_for_settings(&raw, &full, &edit, None)
            .unwrap();
        let cached = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        for smoothness in [50., 0., 100.] {
            edit.color_smoothness = smoothness;
            let old = prior(&edit);
            let before = cpu.render(&raw, &old, &full).unwrap().image;
            let after = cpu.render(&raw, &edit, &full).unwrap().image;
            assert!(before != after, "{pattern}, Smoothness {smoothness}");
            for _ in 0..2 {
                assert!(cached(&old) == before);
                assert!(cached(&edit) == after);
            }
        }
    }
}

#[test]
fn unchanged_defaults_preview_ai_and_v1() {
    let cpu = CpuRenderer::default();
    let raw = step("RGGB");
    let mut edit = selected();
    // This check includes Color 26, which still used the default radius
    // in the integer revision. The next revision starts moving above 25.
    edit.smooth_color_steps = false;
    let unchanged = |s: &DevelopSettings, params| {
        let render = |edit: &DevelopSettings| cpu.render(&raw, edit, &params).unwrap().image;
        assert!(render(s) == render(&prior(s)));
    };
    for amount in [0., 25., 26.] {
        edit.color_nr = amount;
        for smoothness in [50., 100.] {
            edit.color_smoothness = smoothness;
            unchanged(&edit, RenderParams::full());
        }
    }
    edit.color_nr = 100.;
    unchanged(
        &edit,
        RenderParams {
            downsample: 3,
            region: None,
        },
    );
    edit.ai_denoise.enabled = true;
    let plate = AiPlate::new(W, H, vec![[16000, 20000, 19000]; W * H]).unwrap();
    let render = |s: &DevelopSettings| {
        cpu.render_with_ai_plate(&raw, s, &RenderParams::full(), Some(plate.clone()))
            .unwrap()
            .image
    };
    assert!(render(&edit) == render(&prior(&edit)));
    edit.ai_denoise.enabled = false;
    edit.process_version = rpe_core::ProcessVersion::V1;
    unchanged(&edit, RenderParams::full());
}

#[test]
fn mask_noise_matches_global_in_native_windows() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = step(pattern);
        let mut global = selected();
        global.luma_nr = 60.;
        global.color_nr = 60.;
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.noise = 60.;
        let mut local = selected();
        local.color_nr = 0.;
        local.masks.push(mask);
        let render = |s: &DevelopSettings, params| cpu.render(&raw, s, &params).unwrap().image;
        let full = render(&global, RenderParams::full());
        assert!(full == render(&local, RenderParams::full()));
        assert!(full != render(&prior(&local), RenderParams::full()));
        let patch = render(&local, RenderParams::for_region(37, 41, 71, 47));
        for (row, pixels) in patch.rgba.chunks_exact(71 * 4).enumerate() {
            let i = ((41 + row) * W + 37) * 4;
            assert_eq!(pixels, &full.rgba[i..i + 71 * 4]);
        }
    }
}

// Six-pixel differences expose broader chroma noise than adjacent pixels.
fn chroma_rms(image: &RenderedImage) -> f32 {
    let mut power = 0.;
    let mut count = 0.;
    for y in 12..H - 12 {
        for x in 12..W - 18 {
            let d = red_minus_blue(image, x + 6, y) - red_minus_blue(image, x, y);
            power += d * d;
            count += 1.;
        }
    }
    (power / count).sqrt()
}

#[test]
fn strong_color_still_suppresses_noise_on_a_dark_flat() {
    for pattern in ["RGGB", XTRANS] {
        let raw = chart(pattern, |x, y| {
            let seed = (y * W + x) as u32;
            let n = seed.wrapping_mul(1_664_525).wrapping_add(321);
            let noise = ((n ^ (n >> 13)).wrapping_mul(2_246_822_519) >> 24) as f32;
            [0.006 + 0.004 * (noise - 127.5) / 127.5; 3]
        });
        for fine in [false, true] {
            let [off, normal, strong] = measure(&raw, fine, [0., 25., 100.], chroma_rms);
            let context = format!(
                "{pattern} fine={fine} R-B lag 6 RMS at Color 0/25/100: {off:.3}/{normal:.3}/{strong:.3}"
            );
            println!("{context}");
            assert!(strong < 0.4 * off, "{context}");
            // Color 25 already leaves little to remove.
            assert!(normal < 0.3 * off && strong < 1.02 * normal, "{context}");
        }
    }
}
