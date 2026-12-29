//! Native synthetic CFA charts and byte-exact crop comparisons for #497.

#[path = "demosaic/background.rs"]
mod background;
#[path = "demosaic/color.rs"]
mod color_edges;
#[path = "demosaic/color_spread.rs"]
mod color_spread;
#[path = "demosaic/color_steps.rs"]
mod color_steps;
#[path = "demosaic/edge_tint.rs"]
mod edge_tint;
#[path = "demosaic/luminance.rs"]
mod luminance;
#[path = "demosaic/signed.rs"]
mod signed;
#[path = "demosaic/xtrans_guide.rs"]
mod xtrans_guide;

use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, micro, render::demosaic, test_support::XTRANS, AiPlate, CpuRenderer, DecodedRaw,
    DevelopSettings, Mask, MaskGeometry, RangeMask, RenderParams, Renderer, WorkingImage,
};
use std::{sync::atomic::AtomicBool, time::Instant};

// Both native starting phases reported by the decoder for supported Fuji files.
const XTRANS_SHIFTED: &str = "RBGBRGGGRGGBGGBGGRBRGRBGGGBGGRGGRGGB";
const PATTERNS: [&str; 6] = ["RGGB", "GRBG", "GBRG", "BGGR", XTRANS, XTRANS_SHIFTED];
const W: usize = 192;
const H: usize = 144;
const LEFT: usize = 5;
const TOP: usize = 3;
type Rgb = [f32; 3];

fn mosaic(pattern: &str, fill: impl Fn(usize, usize) -> Rgb) -> DecodedRaw {
    let (width, height) = (W + LEFT + 7, H + TOP + 5);
    let period = if pattern.len() == 36 { 6 } else { 2 };
    let black: Vec<f32> = (0..pattern.len()).map(|i| (30 + i) as f32).collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Test", "model":"Synthetic", "orientation":"Normal", "width":width,
        "height":height, "cfa_pattern":pattern, "bits_per_sample":14, "white_level":16383,
        "black_levels":black, "wb_coeffs":[1.,1.,1.,1.], "crop_area":[LEFT,TOP,W,H],
        // These charts have no noise. Without an ISO, the engine expects ISO 400 noise.
        "iso":100
    }))
    .unwrap();
    let mut samples = vec![0; width * height];
    for y in TOP..TOP + H {
        for x in LEFT..LEFT + W {
            let p = (y % period) * period + x % period;
            let plane = match pattern.as_bytes()[p] {
                b'R' => 0,
                b'G' => 1,
                _ => 2,
            };
            let v = fill(x - LEFT, y - TOP)[plane];
            samples[y * width + x] = (black[p] + (16383. - black[p]) * v).round() as u16;
        }
    }
    DecodedRaw {
        metadata,
        width,
        height,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn trial(raw: &DecodedRaw, params: RenderParams) -> WorkingImage {
    demosaic::working_image(&CpuRenderer::default(), raw, &params, None)
        .unwrap()
        .unwrap()
}

fn feather(x: usize, y: usize) -> Rgb {
    // Curved barbs, roughly 3 to 7 pixels apart, on a gently tinted surface.
    let (x, y) = (x as f32, y as f32);
    let v = 0.48 + 0.28 * ((0.93 + 0.0032 * x) * x + 0.7 * y + 0.0013 * y * y).sin();
    [v + 0.08, v, v - 0.09]
}

fn selected() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    plain_v2(&mut s);
    s.edge_demosaic = true;
    s
}

#[test]
fn fit_is_exactly_reduced_from_the_native_reconstruction() {
    let cpu = CpuRenderer::default();
    let settings = selected();
    for pattern in ["RGGB", XTRANS, XTRANS_SHIFTED] {
        let raw = mosaic(pattern, feather);
        let full = trial(&raw, RenderParams::full());
        for ds in [1, 2, 3, 4, 6, 40, 500] {
            let params = RenderParams {
                downsample: ds,
                region: None,
            };
            let start = Instant::now();
            let fit = cpu
                .working_image_for_settings(&raw, &params, &settings, None)
                .unwrap();
            println!(
                "{}x{} {pattern} 1/{ds} {:.2} ms",
                W,
                H,
                start.elapsed().as_secs_f64() * 1000.
            );
            for (i, p) in fit.camera_rgb().iter().enumerate() {
                let x = (i % fit.width) * ds;
                let y = (i / fit.width) * ds;
                let mut mean = [0.; 3];
                for v in y..(y + ds).min(H) {
                    for u in x..(x + ds).min(W) {
                        for (c, value) in mean.iter_mut().zip(full.camera_rgb()[v * W + u]) {
                            *c += value;
                        }
                    }
                }
                assert_eq!(*p, mean.map(|v| v / (ds.min(W) * ds.min(H)) as f32));
            }
        }
    }
}

#[test]
fn old_edits_unsupported_sensors_and_ai_keep_standard_mosaics() {
    let cpu = CpuRenderer::default();
    let params = RenderParams::full();
    let raw = mosaic("GRBG", feather);
    let standard = cpu.working_image(&raw, &params, None).unwrap();
    let mut edit = DevelopSettings::default();
    let v1 = edit.to_json().unwrap();
    assert!(!v1.contains("edge_demosaic"));
    edit.edge_demosaic = true;
    assert!(!edit.uses_edge_demosaic());
    assert!(standard.matches_demosaic(&raw, &edit));
    let mut off = DevelopSettings::from_json(&v1).unwrap();
    plain_v2(&mut off);
    assert!(!off.to_json().unwrap().contains("edge_demosaic"));
    let mut s = selected();
    assert_eq!(
        s,
        DevelopSettings::from_json(&s.to_json().unwrap()).unwrap()
    );
    assert!(cpu
        .working_image_for_settings(&raw, &params, &s, Some(&AtomicBool::new(true)))
        .is_none());
    let mut edge = cpu
        .working_image_for_settings(&raw, &params, &s, None)
        .unwrap();
    assert!(!edge.matches_demosaic(&raw, &off));
    let old = cpu.render(&raw, &off, &params).unwrap().image;
    assert!(cpu.render_working(&edge, &raw, &off, None).unwrap() == old);
    assert!(cpu.render_working(&edge, &raw, &s, None).unwrap() != old);
    let plate = AiPlate::new(W, H, vec![[16000, 20000, 19000]; W * H]).unwrap();
    assert!(cpu.set_ai_plate(&mut edge, Some(plate.clone())));
    for edit in [&mut s, &mut off] {
        edit.ai_denoise.enabled = true;
        edit.ai_denoise.amount = 45.;
    }
    assert!(standard.matches_demosaic(&raw, &s));
    let mut zero = off.clone();
    zero.ai_denoise.amount = 0.;
    assert!(!standard.matches_demosaic(&raw, &zero));
    let expected = cpu
        .render_with_ai_plate(&raw, &off, &params, Some(plate))
        .unwrap()
        .image;
    assert!(cpu.render_working(&edge, &raw, &s, None).unwrap() == expected);
    let mut other = raw;
    other.metadata.cfa_pattern = "RGBG".to_string();
    assert!(!demosaic::supported(&other.metadata));
    assert!(
        cpu.working_image_for_settings(&other, &params, &selected(), None)
            .unwrap()
            == cpu.working_image(&other, &params, None).unwrap()
    );
}

#[test]
fn cached_preview_overlays_and_export_regions_follow_the_edit() {
    let cpu = CpuRenderer::default();
    let raw = mosaic(XTRANS_SHIFTED, feather);
    let mut s = selected();
    s.sharpen.masking = 32.;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.components[0].range = Some(RangeMask {
        low: 0.43,
        high: 0.78,
        feather: 0.2,
        ..Default::default()
    });
    mask.adjustments.exposure = 0.4;
    s.masks.push(mask);
    for downsample in [1, 2, 3, 4, 6] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let old = cpu.working_image(&raw, &params, None).unwrap();
        let new = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        assert!(!old.matches_demosaic(&raw, &s));
        let photo = cpu.render(&raw, &s, &params).unwrap().image;
        for head in [&old, &new] {
            assert!(cpu.render_working(head, &raw, &s, None).unwrap() == photo);
        }
        let coverage = |h: &WorkingImage| {
            cpu.render_mask_coverage(h, &raw, &s, &s.masks[0], None)
                .unwrap()
        };
        assert!(coverage(&old) == coverage(&new));
        let overlay = |h: &WorkingImage| cpu.render_sharpen_mask(h, &raw, &s, None).unwrap();
        assert!(overlay(&old) == overlay(&new));
        let tile = cpu
            .render(
                &raw,
                &s,
                &RenderParams {
                    downsample,
                    region: Some((36, 24, 72, 72)),
                },
            )
            .unwrap()
            .image;
        for y in 0..tile.height {
            let i = 4 * ((24 / downsample + y) * photo.width + 36 / downsample);
            let row = 4 * tile.width;
            assert_eq!(&tile.rgba[y * row..(y + 1) * row], &photo.rgba[i..i + row]);
        }
    }
}

#[test]
fn absolute_phase_measured_texture_samples_and_region_seams() {
    for pattern in PATTERNS {
        let raw = mosaic(pattern, feather);
        let full = trial(&raw, RenderParams::full());
        let mut worst = 0.0f32;
        let mut xtrans_moved = (0.0f64, 0.0f32);
        for (i, pixel) in full.camera_rgb().iter().enumerate() {
            let (x, y) = (LEFT + i % W, TOP + i / W);
            let p = raw.metadata.cfa_color_at(y, x).plane();
            let period = raw.metadata.cfa_dims().0;
            let black = raw.metadata.black_levels[(y % period) * period + x % period];
            let sample = raw.samples[y * raw.width + x] as f32;
            let measured = (sample - black) * (1. / (16383. - black));
            if period == 6 {
                xtrans_moved.0 += f64::from(pixel[p] - measured);
                xtrans_moved.1 = xtrans_moved.1.max((pixel[p] - measured).abs());
            } else {
                // The Bayer mosaic filter may move a sample, but by no more than
                // the largest sensor noise at this chart's ISO 100 (#715).
                let noise = (3.8e-5 * measured / 0.64).sqrt();
                worst = worst.max((pixel[p] - measured).abs() / noise);
            }
            assert!(pixel.iter().all(|v| v.is_finite() && *v >= 0.));
        }
        println!("{pattern} moved samples by {worst} times their noise");
        assert!(
            worst < 3.5,
            "{pattern} moved a sample by {worst} times its noise"
        );
        // The X-Trans grain filter softens strong fine detail, which sharpening
        // restores. It must stay close to neutral on average (#715).
        let (sum, most) = xtrans_moved;
        let mean = sum / (W * H) as f64;
        assert!(mean.abs() < 0.01 && most < 0.16, "{pattern} {mean} {most}");
        // Odd offsets, a one-pixel corner, adjacent slices crossing internal
        // band boundaries, and clipping to the recommended camera crop.
        for (x, y, w, h) in [
            (0, 0, 1, 1),
            (7, 9, 57, 73),
            (64, 9, 85, 73),
            (0, 31, W, 3),
            (W - 13, H - 39, 32, 54),
            (W - 1, H - 1, 1, 1),
        ] {
            let part = trial(&raw, RenderParams::for_region(x, y, w, h));
            assert_eq!((part.width, part.height), (w.min(W - x), h.min(H - y)));
            for (j, line) in part.camera_rgb().chunks(part.width).enumerate() {
                let first = (y + j) * W + x;
                assert_eq!(
                    line,
                    &full.camera_rgb()[first..first + part.width],
                    "{pattern} row {j}"
                );
            }
        }
    }
}

#[test]
fn constant_color_preserves_gain_and_ignores_masked_borders() {
    let expected = [0.21, 0.84, 0.05];
    for pattern in PATTERNS {
        let mut raw = mosaic(pattern, |_, _| expected);
        raw.metadata.wb_coeffs = [1.98, 1., 1.32, 1.];
        for p in trial(&raw, RenderParams::full()).camera_rgb() {
            for c in 0..3 {
                assert!((p[c] - expected[c]).abs() < 0.0003, "{pattern} {p:?}");
            }
        }
    }
}

#[test]
fn rotated_x_trans_tiles_keep_their_sensor_phase() {
    let pattern: String = (0..36)
        .map(|i| XTRANS.as_bytes()[((i % 6 + 1) % 6) * 6 + (i / 6 + 4) % 6] as char)
        .collect();
    let raw = mosaic(&pattern, feather);
    let full = trial(&raw, RenderParams::full());
    let part = trial(&raw, RenderParams::for_region(11, 13, 1, 1));
    assert_eq!(part.camera_rgb()[0], full.camera_rgb()[13 * W + 11]);
}

#[test]
fn rejects_unsupported_inputs_and_honors_cancellation() {
    let mut raw = mosaic("RGGB", feather);
    let cpu = CpuRenderer::default();
    let params = RenderParams::full();
    let cancelled = AtomicBool::new(true);
    assert!(
        demosaic::working_image(&cpu, &raw, &params, Some(&cancelled))
            .unwrap()
            .is_none()
    );
    let invalid =
        |raw: &DecodedRaw, params| demosaic::working_image(&cpu, raw, &params, None).is_err();
    assert!(invalid(
        &raw,
        RenderParams {
            downsample: 2,
            region: None
        }
    ));
    assert!(invalid(&raw, RenderParams::for_region(0, 0, 0, 1)));
    // The last tile has the correct channel counts but misplaced R/B sites.
    for bad in [
        "",
        "RRRR",
        "RGBG",
        "RGB",
        "GGRGGBGGBGGRRBGRBGGGBGGRGGRGGBBRGBRG",
    ] {
        raw.metadata.cfa_pattern = bad.into();
        assert!(invalid(&raw, params));
    }
    raw.metadata.cfa_pattern = "RGB".repeat(12);
    assert!(invalid(&raw, params));
    raw.metadata.cfa_pattern = "BGGR".into();
    raw.samples.pop();
    assert!(invalid(&raw, params));
}

#[derive(Default, Debug)]
struct Metrics {
    luma: f64,
    chroma: f64,
    zipper: f64,
}

type Chart = fn(usize, usize) -> Rgb;

fn scores(image: &WorkingImage, chart: Chart, narrow: bool) -> Metrics {
    let mut score = Metrics::default();
    let mut n = 0.;
    let diff = |x, y| {
        let pixel: Rgb = image.camera_rgb()[y * W + x];
        let target = chart(x, y);
        let [r, g, b] = std::array::from_fn(|c| f64::from(pixel[c] - target[c]));
        [(r + 2. * g + b) / 4., r - g, b - g]
    };
    let margin = if narrow { W / 2 - 5 } else { 6 };
    for y in 6..H - 6 {
        for x in margin..W - margin {
            let [l, u, v] = diff(x, y);
            score.luma += l * l;
            score.chroma += (u * u + v * v) / 2.;
            score.zipper += (l - diff(x, y - 1)[0]).powi(2);
            n += 1.;
        }
    }
    Metrics {
        luma: (score.luma / n).sqrt(),
        chroma: (score.chroma / n).sqrt(),
        zipper: (score.zipper / n).sqrt(),
    }
}

#[test]
fn synthetic_detail_tradeoffs() {
    let charts: [(&str, Chart, bool); 7] = [
        (
            "lines",
            |x, _| [if x % 9 < 2 { 0.85 } else { 0.15 }; 3],
            false,
        ),
        ("feather", feather, false),
        (
            "moire",
            |x, y| {
                let a = x as f32 + 0.17 * y as f32;
                [0.5 + 0.34 * (0.75 * a + 0.0052 * a * a).sin(); 3]
            },
            false,
        ),
        (
            "zipper",
            |x, _| [if x < W / 2 { 0.07 } else { 0.88 }; 3],
            true,
        ),
        // Isolate two limitations: no green edge to guide interpolation,
        // and aliasing along a diagonal at the sensor sampling limit.
        (
            "equal_green",
            |x, _| {
                if x < W / 2 {
                    [0.91, 0.45, 0.08]
                } else {
                    [0.11, 0.45, 0.88]
                }
            },
            true,
        ),
        (
            "diagonal",
            |x, y| [if (x + y) % 4 < 2 { 0.8 } else { 0.2 }; 3],
            false,
        ),
        (
            "saturated",
            |x, _| {
                if x < W / 2 {
                    [1., 0.08, 0.04]
                } else {
                    [0.06, 0.76, 0.94]
                }
            },
            true,
        ),
    ];
    let cpu = CpuRenderer::default();
    println!("pattern chart default_ms edge_ms default_y edge_y default_chroma edge_chroma default_zipper edge_zipper");
    for pattern in PATTERNS {
        for (name, chart, narrow) in charts {
            let raw = mosaic(pattern, chart);
            let now = Instant::now();
            let base = cpu
                .working_image(&raw, &RenderParams::full(), None)
                .unwrap();
            let base_ms = now.elapsed().as_secs_f64() * 1000.;
            let now = Instant::now();
            let edge = trial(&raw, RenderParams::full());
            let edge_ms = now.elapsed().as_secs_f64() * 1000.;
            let before = scores(&base, chart, narrow);
            let after = scores(&edge, chart, narrow);
            println!(
                "{pattern} {name} {base_ms:.2} {edge_ms:.2} {:.5} {:.5} {:.5} {:.5} {:.5} {:.5}",
                before.luma, after.luma, before.chroma, after.chroma, before.zipper, after.zipper
            );
            assert!(after.luma.is_finite() && after.chroma.is_finite() && after.zipper.is_finite());
            if matches!(name, "lines" | "zipper" | "saturated" | "feather" | "moire") {
                assert!(
                    after.luma < before.luma && after.chroma < before.chroma,
                    "{pattern} {name} {before:?} {after:?}"
                );
            }
            if name == "zipper" {
                assert!(after.zipper < 0.01, "{pattern} {after:?}");
            }
            if pattern.len() == 36 && matches!(name, "equal_green" | "saturated" | "zipper") {
                // The grain filter softens the step evenly along its length.
                let step = match name {
                    "equal_green" => 0.001,
                    "saturated" => 0.025,
                    _ => 0.06,
                };
                assert!(
                    after.luma < step && after.chroma < 0.001 && after.zipper < 0.001,
                    "{pattern} {name} {after:?}"
                );
            }
            if pattern.len() == 4 {
                if name == "feather" {
                    // Copying each red and blue sample into green scores 0.005 here,
                    // because this chart has the same detail in every channel. In
                    // photos it also copies color detail, as jagged edges and dots
                    // (#715).
                    assert!(
                        after.luma < 0.014 && after.chroma < 0.017 && after.zipper < 0.020,
                        "{pattern} {name} {after:?}"
                    );
                } else if name == "moire" {
                    assert!(
                        after.luma < 0.010 && after.chroma < 0.010 && after.zipper < 0.012,
                        "{pattern} {name} {after:?}"
                    );
                } else if name == "saturated" {
                    assert!(
                        after.luma < 0.010 && after.zipper < 0.005,
                        "{pattern} {name} {after:?}"
                    );
                }
            }
        }
    }
}

// Independent triangular noise on raw samples, before the as-shot gains.
fn noisy(pattern: &str, sigma: f32, fill: impl Fn(usize, usize) -> Rgb) -> DecodedRaw {
    let mut raw = mosaic(pattern, fill);
    let mut rng = 529u32;
    let mut random = || {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        rng as f32 / u32::MAX as f32
    };
    for sample in &mut raw.samples {
        if *sample > 0 {
            let n = (random() - random()) * 6f32.sqrt() * sigma;
            *sample = (f32::from(*sample) + n * 16383.).round().clamp(0., 16383.) as u16;
        }
    }
    raw.metadata.wb_coeffs = [2., 1., 1.5, 1.];
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw
}

fn neutral(_: usize, _: usize) -> Rgb {
    [0.21, 0.42, 0.28]
}

fn fine(x: usize, y: usize) -> Rgb {
    let l = 0.42 + 0.08 * (x as f32 * 1.14 + y as f32 * 0.4).sin();
    [l / 2., l, l / 1.5]
}

#[test]
fn x_trans_luma_matches_explicit_probes_and_rebuilds_stale_heads_before_filtering() {
    use rpe_core::render::{render_luma_candidate, render_luma_working};
    let cpu = CpuRenderer::default();
    let params = RenderParams::full();
    let mut s = selected();
    s.sharpen.amount = 0.;
    s.luma_nr = 80.;
    s.color_nr = 0.;
    let standard = DevelopSettings {
        edge_demosaic: false,
        ..s.clone()
    };
    for pattern in [XTRANS, XTRANS_SHIFTED] {
        let raw = noisy(pattern, 0.018, fine);
        let old = cpu.working_image(&raw, &params, None).unwrap();
        let probe = trial(&raw, params);
        let edge = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        let image = cpu.render(&raw, &s, &params).unwrap().image;
        let regular = cpu.render(&raw, &standard, &params).unwrap().image;
        assert!(image != regular);
        assert!(image == cpu.render_working(&probe, &raw, &standard, None).unwrap());
        assert!(image == render_luma_working(&cpu, &probe, &raw, &standard).unwrap());
        assert!(image == render_luma_working(&cpu, &old, &raw, &s).unwrap());
        assert!(regular == render_luma_working(&cpu, &edge, &raw, &standard).unwrap());
        assert!(
            image
                == render_luma_candidate(&cpu, &raw, &s, &params)
                    .unwrap()
                    .image
        );
        let mut unfiltered = s.clone();
        unfiltered.luma_nr = 0.;
        assert!(image != cpu.render(&raw, &unfiltered, &params).unwrap().image);
    }
}

#[test]
fn x_trans_noise_and_fine_structure() {
    let cpu = CpuRenderer::default();
    let mut settings = DevelopSettings {
        color_nr: 0.,
        luma_nr: 0.,
        ..Default::default()
    };
    settings.sharpen.amount = 0.;
    let default = |raw: &DecodedRaw| cpu.working_image(raw, &RenderParams::full(), None).unwrap();
    for pattern in [XTRANS, XTRANS_SHIFTED] {
        for sigma in [0.004, 0.018] {
            let flat = noisy(pattern, sigma, neutral);
            let texture = noisy(pattern, sigma, fine);
            let measure = |head: WorkingImage, detail: WorkingImage| {
                let flat_errors = scores(&head, neutral, false);
                let img = cpu.render_working(&head, &flat, &settings, None).unwrap();
                let noise = micro::measure(&img).chroma_noise;
                let detail_errors = scores(&detail, fine, false);
                (noise, flat_errors, detail_errors)
            };
            let before = measure(default(&flat), default(&texture));
            let after = measure(
                trial(&flat, RenderParams::full()),
                trial(&texture, RenderParams::full()),
            );
            println!("noise {pattern} sigma={sigma} (Lab, flat, detail) before {before:?} after {after:?}");
            // Edge-aware X-Trans preserves measured sensor sites without a 9x9
            // flat box blur (#665): bound flat noise gain relative to input
            // sigma while keeping fine-structure reconstruction far sharper
            // than the 6x6 box default.
            let sigma_f64 = f64::from(sigma);
            assert!(after.1.luma < 0.85 * sigma_f64, "{pattern} {after:?}");
            assert!(after.1.chroma < 1.10 * sigma_f64, "{pattern} {after:?}");
            assert!(after.2.luma < 0.5 * before.2.luma && after.2.chroma < 0.5 * before.2.chroma);
        }
    }
}

#[test]
fn x_trans_preserves_dark_high_iso_fine_texture() {
    // Regression for #665: dark low-contrast textures (linear mean ~0.02,
    // amplitude ~0.005, periods 2.5-6 px) with high-ISO noise must retain
    // high signal correlation instead of collapsing under a flat-area blur.
    for pattern in [XTRANS, XTRANS_SHIFTED] {
        for period in [2.6_f32, 4.0, 6.0] {
            let dark_tex = |x: usize, y: usize| -> Rgb {
                let s = 0.020
                    + 0.005 * (std::f32::consts::TAU * (x as f32 + y as f32 * 0.35) / period).sin();
                [s / 2., s, s / 1.5]
            };
            let raw = noisy(pattern, 0.005, dark_tex);
            let head = trial(&raw, RenderParams::full());
            let (mut num, mut den) = (0.0f64, 0.0f64);
            for y in 8..H - 8 {
                for x in 8..W - 8 {
                    let target = f64::from(dark_tex(x, y)[1] - 0.020);
                    let got = f64::from(head.camera_rgb()[y * W + x][1] - 0.020);
                    num += target * got;
                    den += target * target;
                }
            }
            let retention = num / den;
            let min_retention = if period < 3.0 {
                // The grain filter alone keeps about half here. It acts the same
                // in flat and textured areas, so sharpening can restore it.
                0.18
            } else if period < 5.0 {
                0.48
            } else {
                0.70
            };
            assert!(
                retention > min_retention,
                "{pattern} period={period} retention={retention:.3}"
            );
        }
    }
}

#[test]
fn x_trans_weak_detail_and_flat_transitions_share_the_whole_frame_result() {
    fn weak(x: usize, y: usize) -> Rgb {
        if x < W / 2 {
            return neutral(x, y);
        }
        let s = 0.42 + 0.02 * (x as f32 * 1.14 + y as f32 * 0.4).sin();
        [s / 2., s, s / 1.5]
    }
    for pattern in [XTRANS, XTRANS_SHIFTED] {
        let raw = noisy(pattern, 0.002, weak);
        let head = trial(&raw, RenderParams::full());
        let base = CpuRenderer::default()
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let signal = |img: &WorkingImage| {
            let mut sum = 0.;
            let mut total = 0.;
            for y in 8..H - 8 {
                for x in W / 2 + 8..W - 8 {
                    let target = f64::from(weak(x, y)[1] - 0.42);
                    sum += target * f64::from(img.camera_rgb()[y * W + x][1] - 0.42);
                    total += target * target;
                }
            }
            sum / total
        };
        println!(
            "weak texture projection {pattern} {:.3} -> {:.3}",
            signal(&base),
            signal(&head)
        );
        assert!((0.7..1.1).contains(&signal(&head)));
        let crop = trial(&raw, RenderParams::for_region(23, 19, 135, 89));
        for (j, row) in crop.camera_rgb().chunks(crop.width).enumerate() {
            let start = (j + 19) * W + 23;
            assert_eq!(row, &head.camera_rgb()[start..start + crop.width]);
        }
    }
}

#[test]
fn bayer_nyquist_moire_suppression_preserves_vivid_edges_and_crop_identity() {
    use rpe_core::render::viewport;
    // Left half (x < 96): dark neutral T ≈ 2.22 px diagonal feather barbs
    // beside a bright vertical shaft (x = 84..90) so across_light_step fires.
    // Right half (x >= 96): vivid red-to-green macro boundary (no Nyquist).
    let freq = std::f32::consts::TAU / 2.22;
    let mut raw = mosaic("RGGB", |x, y| {
        if x < W / 2 {
            if (84..90).contains(&x) {
                [0.35 / 2.5, 0.35, 0.35 / 1.6]
            } else {
                let g = 0.045 + 0.018 * ((x as f32 + y as f32 * 0.75) * freq).cos();
                [g / 2.5, g, g / 1.6]
            }
        } else if y < H / 2 {
            [0.24 / 2.5, 0.06, 0.05 / 1.6]
        } else {
            [0.06 / 2.5, 0.24, 0.06 / 1.6]
        }
    });
    raw.metadata.wb_coeffs = [2.5, 1.0, 1.6, 1.0];
    raw.metadata.iso = Some(125);
    let cpu = CpuRenderer::default();
    let render_with = |color_nr: f32, win: (usize, usize, usize, usize)| {
        let mut s = DevelopSettings::default();
        plain_v2(&mut s);
        s.signed_color_guide = true;
        s.set_edge_demosaic(true);
        s.float_sharpen = true;
        s.luma_nr = 0.0;
        s.color_nr = color_nr;
        let params = viewport::params(&raw, &s, win).unwrap();
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        viewport::render_checked(&cpu, &head, &raw, &s, win, None)
            .unwrap()
            .unwrap()
    };
    let full0 = render_with(0.0, (0, 0, W, H));
    let full60 = render_with(60.0, (0, 0, W, H));

    // 1. Chroma variance on the dark Nyquist barb patch beside the bright shaft
    //    must drop strongly with V2 Color NR 60.
    let patch_chroma_std = |img: &rpe_core::RenderedImage| {
        let mut rg = Vec::new();
        let mut bg = Vec::new();
        for y in 24..H - 24 {
            for x in 20..80 {
                let k = (y * img.width + x) * 4;
                rg.push(img.rgba[k] as f32 - img.rgba[k + 1] as f32);
                bg.push(img.rgba[k + 2] as f32 - img.rgba[k + 1] as f32);
            }
        }
        let std = |v: &[f32]| {
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|a| (a - m) * (a - m)).sum::<f32>() / v.len() as f32).sqrt()
        };
        std(&rg).hypot(std(&bg))
    };
    let c0 = patch_chroma_std(&full0);
    let c60 = patch_chroma_std(&full60);
    assert!(
        c60 < c0 * 0.55,
        "Nyquist moiré near bright step not suppressed: c0={c0:.2} c60={c60:.2}"
    );

    // 2. Vivid red and green patches must retain >95% of their saturation.
    let vivid_chroma = |img: &rpe_core::RenderedImage| {
        let mut sum = 0.0f64;
        let mut n = 0usize;
        for y in 20..H - 20 {
            if (H / 2 - 4..H / 2 + 4).contains(&y) {
                continue;
            }
            for x in 116..W - 20 {
                let k = (y * img.width + x) * 4;
                let rg = img.rgba[k] as f64 - img.rgba[k + 1] as f64;
                let bg = img.rgba[k + 2] as f64 - img.rgba[k + 1] as f64;
                sum += rg.hypot(bg);
                n += 1;
            }
        }
        sum / n as f64
    };
    let v0 = vivid_chroma(&full0);
    let v60 = vivid_chroma(&full60);
    assert!(
        v60 > v0 * 0.95,
        "vivid patches desaturated: v0={v0:.2} v60={v60:.2}"
    );

    // 3. 1:1 crop spanning the moiré zone and bright shaft must match full render bit-for-bit.
    let win = (29, 27, 96, 80);
    let crop60 = render_with(60.0, win);
    for y in 0..win.3 {
        let full_off = ((win.1 + y) * W + win.0) * 4;
        let crop_off = y * win.2 * 4;
        assert_eq!(
            &crop60.rgba[crop_off..crop_off + win.2 * 4],
            &full60.rgba[full_off..full_off + win.2 * 4],
            "1:1 crop diverged from full render at row {y}"
        );
    }
}

#[test]
fn new_ai_reconstructs_the_same_sensor_detail_on_both_processes() {
    let cpu = CpuRenderer::default();
    let params = RenderParams::full();
    for pattern in PATTERNS {
        let raw = mosaic(pattern, feather);
        let original = cpu.working_image(&raw, &params, None).unwrap();
        let mut v1 = DevelopSettings::default();
        let before = v1.clone();
        rpe_core::develop::set_ai_denoise(&mut v1, true);
        assert_eq!(v1.process_version, before.process_version);
        let mut v2 = selected();
        rpe_core::develop::set_ai_denoise(&mut v2, true);
        let full = cpu.ai_input(&raw, &params, &v1, None).unwrap();
        assert_eq!(
            rpe_core::render::camera_dimensions(&raw),
            (full.width, full.height)
        );
        assert_ne!(full.camera_rgb(), original.camera_rgb());
        let mut manual = selected();
        manual.signed_color_guide = false;
        let prior = cpu
            .working_image_for_settings(&raw, &params, &manual, None)
            .unwrap();
        assert!(!prior.matches_demosaic(&raw, &v1));
        assert_eq!(
            cpu.ai_input(&raw, &params, &v2, None).unwrap().camera_rgb(),
            full.camera_rgb()
        );
        let mut first = v2.clone();
        first.v2_minor = rpe_core::V2Minor::V2_0;
        v2.v2_minor = rpe_core::V2Minor::V2_1;
        for s in [&v1, &first, &v2] {
            let loaded = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
            let preview = cpu
                .working_image_for_settings(&raw, &params, &loaded, None)
                .unwrap();
            assert_eq!(preview.camera_rgb(), full.camera_rgb());
            assert!(!original.matches_demosaic(&raw, s));
            let mut old = loaded;
            old.ai_denoise.input_version = rpe_core::V2Minor::V2_0;
            let saved = old.to_json().unwrap();
            assert!(!saved.contains("input_version"));
            assert_eq!(
                cpu.ai_input(
                    &raw,
                    &params,
                    &DevelopSettings::from_json(&saved).unwrap(),
                    None
                )
                .unwrap()
                .camera_rgb(),
                original.camera_rgb()
            );
        }
        rpe_core::develop::set_ai_denoise(&mut v1, false);
        assert_eq!(v1.process_version, before.process_version);
        assert!(!v1.edge_demosaic);
        assert!(!v1.ai_denoise.detailed_input());
    }
}
