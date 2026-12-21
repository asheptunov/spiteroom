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
                [[3., 0.5, 0.5], [6., 3., 0.5], [9.5, 6., 3.]],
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
            [[12., 0.75, 0.5], [14.5, 6., 1.], [12.5, 7., 4.]],
        );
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
            assert!(strong <= 0.95 * normal, "{context}");
        }
    }
}
