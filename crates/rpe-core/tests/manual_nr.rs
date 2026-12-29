//! Compare manual Luminance settings on the same noisy Bayer frame (#490).
//! Run `cargo test -p rpe-core --test manual_nr -- --nocapture` for the table.
//! A synthetic contrast measurement complements the real 1:1 crops in
//! micro_samples, where noise itself can increase measured acutance.

use rpe_core::render::{render_luma_candidate, render_luma_working};
use rpe_core::test_support::plain_v2;
use rpe_core::test_support::XTRANS;
use rpe_core::{
    color, CpuRenderer, DecodedRaw, DevelopSettings, ImageMetadata, Orientation, Profile,
    RenderParams, RenderedImage, Renderer, Sharpen,
};

const PATCH: usize = 128;
const WIDTH: usize = 3 * PATCH;
const MARGIN: usize = 16;

// Flat, fine and coarse. Slant the gratings to sample different Bayer and
// filter-grid phases. The inner 96 columns contain whole cycles in each row.
fn pattern(x: usize, y: usize) -> f64 {
    let period = match x / PATCH {
        0 => return 0.0,
        1 => 6.0,
        _ => 24.0,
    };
    (std::f64::consts::TAU * (x as f64 + y as f64 / 4.0) / period).cos()
}

fn chart() -> DecodedRaw {
    noisy_chart(150.0)
}

fn noisy_chart(amplitude: f64) -> DecodedRaw {
    chart_levels(820., 100., amplitude)
}

fn chart_levels(base: f64, contrast: f64, amplitude: f64) -> DecodedRaw {
    let mut seed = 490_u32;
    let samples = (0..WIDTH * PATCH)
        .map(|i| {
            // Fixed uniform noise per photosite, independent of the signal.
            // The synthetic noise has no camera or ISO calibration.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = amplitude * (2.0 * f64::from(seed) / f64::from(u32::MAX) - 1.0);
            (base + contrast * pattern(i % WIDTH, i / WIDTH) + noise).round() as u16
        })
        .collect();
    DecodedRaw {
        width: WIDTH,
        height: PATCH,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        metadata: ImageMetadata {
            make: "Synthetic".into(),
            model: "Noise chart".into(),
            lens: None,
            iso: None,
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: WIDTH as u32,
            height: PATCH as u32,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 12,
            white_level: 4095,
            black_levels: vec![0.0; 4],
            wb_coeffs: [1.0; 4],
            color_matrix: color::invert3(&color::SRGB_TO_XYZ_D65).unwrap(),
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        },
    }
}

// Standard deviation of the flat patch and the signed amplitude of each
// grating in L*. Projecting onto the input cosine rejects unrelated detail.
fn measure(image: &RenderedImage) -> [f64; 3] {
    let ds = WIDTH / image.width;
    let patch = PATCH / ds;
    let margin = MARGIN / ds;
    assert_eq!((image.width, image.height), (WIDTH / ds, patch));
    let mut mean = 0.0;
    let mut energy = 0.0;
    let mut amplitude = [0.0; 2];
    for y in margin..patch - margin {
        for x in margin..patch - margin {
            let lightness = |x| {
                let i = (y * image.width + x) * 4;
                let rgb = image.rgba[i..i + 3].try_into().unwrap();
                f64::from(color::srgb8_to_lab(rgb)[0])
            };
            let flat = lightness(x);
            mean += flat;
            energy += flat * flat;
            for (j, sum) in amplitude.iter_mut().enumerate() {
                let col = x + (j + 1) * patch;
                *sum += lightness(col) * pattern(col * ds, y * ds);
            }
        }
    }
    let n = (patch - 2 * margin).pow(2) as f64;
    let noise = (energy / n - (mean / n).powi(2)).max(0.0).sqrt();
    [noise, 2.0 * amplitude[0] / n, 2.0 * amplitude[1] / n]
}

fn manual(luma_nr: f32) -> DevelopSettings {
    DevelopSettings {
        profile: Profile::Linear,
        color_nr: 25.0,
        luma_nr,
        sharpen: Sharpen {
            amount: 0.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn x_trans_shadow_noise_falls_without_losing_faint_texture() {
    let mut raw = chart_levels(50., 12., 24.);
    raw.metadata.cfa_pattern = XTRANS.into();
    raw.metadata.black_levels = vec![0.; 36];
    let renderer = CpuRenderer::default();
    let mut edit = manual(100.);
    plain_v2(&mut edit);
    edit.edge_demosaic = true;
    let full = renderer
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;
    let [noise, _, coarse] = measure(&full);
    edit.luma_nr = 50.;
    let half = renderer
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;
    edit.luma_nr = 100.;
    let [half_noise, half_fine, half_coarse] = measure(&half);
    // Full strength removes a faint 6 px grating along with the noise, as
    // Lightroom does. Half strength keeps it.
    assert!(noise < 0.245, "shadow variation {noise}");
    assert!(coarse > 1.50, "coarse grating {coarse}");
    assert!(half_noise > 2. * noise && half_noise < 0.6);
    assert!(
        half_fine > 0.60 && half_coarse > 1.65,
        "gratings at half strength {half_fine}, {half_coarse}"
    );
    let (x, y, w, h) = (17, 15, 237, 83);
    let patch = renderer
        .render(&raw, &edit, &RenderParams::for_region(x, y, w, h))
        .unwrap()
        .image;
    for (j, row) in patch.rgba.chunks_exact(4 * w).enumerate() {
        let start = 4 * ((j + y) * WIDTH + x);
        assert_eq!(row, &full.rgba[start..start + 4 * w]);
    }
}

#[test]
fn luminance_retention_defaults_are_implicit_and_only_editable_in_v2() {
    let mut edit = DevelopSettings::default();
    for name in ["luma_detail", "luma_contrast"] {
        assert!(!edit.set_slider(name, 35.));
        assert!(!edit.to_json().unwrap().contains(name));
    }
    edit.upgrade_process();
    let neutral = edit.to_json().unwrap();
    let restored = DevelopSettings::from_json(&neutral).unwrap();
    assert_eq!((restored.luma_detail, restored.luma_contrast), (50., 0.));
    assert!(edit.set_slider("luma_detail", 83.));
    assert!(edit.set_slider("luma_contrast", 12.));
    assert_eq!(
        DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap(),
        edit
    );
    edit.reset();
    assert_eq!(edit.to_json().unwrap(), neutral);
}

#[test]
fn luma_limits_are_resolved_when_rendering_without_changing_saved_values() {
    let raw = chart();
    let renderer = CpuRenderer::default();
    let mut defaults = manual(75.);
    plain_v2(&mut defaults);
    for downsample in [1, 2] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let head = renderer.working_image(&raw, &params, None).unwrap();
        let sample = |luma_detail, luma_contrast| {
            let settings = DevelopSettings {
                luma_detail,
                luma_contrast,
                ..defaults.clone()
            };
            renderer
                .render_working(&head, &raw, &settings, None)
                .unwrap()
        };
        assert_eq!(sample(50., 0.), sample(f32::NAN, f32::INFINITY));
        assert_eq!(sample(0., 100.), sample(-15., 111.));
        assert_eq!(sample(100., 0.), sample(123., -90.));
    }
}

#[test]
fn v2_luminance_controls_target_different_spatial_scales() {
    let raw = chart();
    let renderer = CpuRenderer::default();
    for downsample in [1, 2] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let head = renderer.working_image(&raw, &params, None).unwrap();
        let sample = |detail, contrast| {
            let mut s = manual(70.);
            plain_v2(&mut s);
            s.color_nr = 0.;
            s.luma_detail = detail;
            s.luma_contrast = contrast;
            let image = renderer.render_working(&head, &raw, &s, None).unwrap();
            let result = measure(&image);
            println!("1/{downsample} detail {detail}, contrast {contrast}: flat SD, fine, coarse {result:.4?}");
            result
        };
        let smooth = sample(0., 0.);
        let base = sample(50., 0.);
        let fine = sample(100., 0.);
        let coarse = sample(50., 100.);
        // Require a meaningful response above 8-bit quantization, and
        // measure the accompanying noise cost on a signal-free patch.
        assert!(fine[1] > 1.12 * base[1] && base[1] > 1.05 * smooth[1]);
        assert!(coarse[2] > 1.04 * base[2]);
        assert!(fine[0] > base[0] && coarse[0] > base[0]);
        assert!(fine[1] > coarse[1] && coarse[2] > fine[2]);
    }
}

#[test]
fn manual_luminance_reduces_flat_noise_and_preserves_visible_structure() {
    let raw = chart();
    let renderer = CpuRenderer::default();
    let render = |luma_nr| {
        let settings = manual(luma_nr);
        let output = renderer
            .render(&raw, &settings, &RenderParams::full())
            .unwrap();
        measure(&output.image)
    };
    let [noise, fine, coarse] = render(0.0);
    assert!(
        noise > 1.0 && fine > 1.0 && coarse > 1.0,
        "chart must resolve all three signals"
    );
    println!("Luminance | flat SD (L*) | 6 px contrast | 24 px contrast");
    println!("        0 | {noise:12.3} |        100.0% |         100.0%");
    for amount in [25.0, 50.0, 75.0, 100.0] {
        let [sd, a, b] = render(amount);
        println!(
            "{amount:9} | {sd:12.3} | {:12.1}% | {:13.1}%",
            100.0 * a / fine,
            100.0 * b / coarse
        );
        assert!(sd < noise, "Luminance {amount} did not reduce flat noise");
        assert!(b > 0.5 * coarse, "Luminance {amount} erased broad stripes");
        if amount == 25.0 {
            assert!(a > 0.5 * fine, "mild denoising erased fine stripes");
        }
    }
}

#[test]
fn candidate_retains_more_texture_at_matched_flat_noise() {
    let renderer = CpuRenderer::default();
    let raw = chart();
    let head = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let legacy = |amount| {
        renderer
            .render_working(&head, &raw, &manual(amount), None)
            .unwrap()
    };
    let candidate = |amount| render_luma_working(&renderer, &head, &raw, &manual(amount)).unwrap();
    let original = legacy(0.0);
    assert_eq!(original, candidate(0.0));
    let [_, fine, coarse] = measure(&original);
    for amount in [25.0, 50.0, 75.0, 100.0] {
        let [sd, a, b] = measure(&candidate(amount));
        println!(
            "candidate {amount:3}: flat {sd:.3} L*, fine {:.1}%, coarse {:.1}%",
            100.0 * a / fine,
            100.0 * b / coarse
        );
    }

    check_matched_noise(&original, &legacy(50.0), candidate);
    assert_eq!(legacy(0.0), original);
}

#[test]
fn v2_retains_more_texture_at_matched_flat_noise() {
    let renderer = CpuRenderer::default();
    let raw = chart();
    let render = |settings: &DevelopSettings| {
        renderer
            .render(&raw, settings, &RenderParams::full())
            .unwrap()
            .image
    };
    // Exercise the production V2 Color guide and Luminance pass together.
    check_matched_noise(&render(&manual(0.)), &render(&manual(50.)), |amount| {
        let mut edit = manual(amount);
        assert!(plain_v2(&mut edit));
        render(&edit)
    });
}

/// Recover fine detail smooths this harsh chart before Luminance does, so the
/// margin over V1 is smaller. On real photos it matches the detail kept above.
#[test]
fn new_v2_edits_keep_more_texture_than_v1_at_matched_flat_noise() {
    let renderer = CpuRenderer::default();
    let raw = chart();
    let render = |settings: &DevelopSettings| {
        renderer
            .render(&raw, settings, &RenderParams::full())
            .unwrap()
            .image
    };
    let [_, fine, _] = measure(&render(&manual(0.)));
    let [target, old, _] = measure(&render(&manual(50.)));
    let kept = [25., 50.].map(|amount| {
        let mut edit = manual(amount);
        assert!(edit.upgrade_process());
        let [noise, texture, _] = measure(&render(&edit));
        assert!(noise < target);
        texture / fine
    });
    assert!(kept[0] > old / fine, "{kept:?} vs {:.2}", old / fine);
    assert!(kept[1] > 0.35, "{kept:?}");
}

// Compare at equal noise reduction, regardless of slider calibration.
fn check_matched_noise(
    original: &RenderedImage,
    legacy: &RenderedImage,
    candidate: impl Fn(f32) -> RenderedImage,
) {
    let [_, fine, coarse] = measure(original);
    let [target, old_fine, old_coarse] = measure(legacy);
    let (mut low, mut high) = (0.0, 100.0);
    for _ in 0..7 {
        let mid = (low + high) / 2.0;
        if measure(&candidate(mid))[0] > target {
            low = mid;
        } else {
            high = mid;
        }
    }
    let [sd, a, b] = measure(&candidate(high));
    println!("matched at {high:.2}: flat {sd:.3} vs {target:.3} L*, fine {:.1}% vs {:.1}%, coarse {:.1}% vs {:.1}%",
        100.0*a/fine, 100.0*old_fine/fine, 100.0*b/coarse, 100.0*old_coarse/coarse);
    assert!(sd <= target && sd >= target - 0.03);
    assert!(
        a > old_fine + 0.10 * fine,
        "must gain at least ten percentage points"
    );
    assert!(b >= old_coarse, "must preserve broad texture");
}

#[test]
fn candidate_keeps_a_noisy_high_contrast_edge() {
    for cfa in ["RGGB", XTRANS] {
        check_edge(cfa);
    }
}

fn check_edge(cfa: &str) {
    let renderer = CpuRenderer::default();
    let mut raw = chart();
    raw.metadata.cfa_pattern = cfa.into();
    // Offset the dark-to-light step in the flat patch from the block grid.
    let edge = 93;
    for row in raw.samples.chunks_exact_mut(WIDTH) {
        for (x, pixel) in row[..PATCH].iter_mut().enumerate() {
            if x >= edge {
                *pixel += 1800;
            }
        }
    }
    let edge_contrast = |amount| {
        let image = render_luma_candidate(&renderer, &raw, &manual(amount), &RenderParams::full())
            .unwrap()
            .image;
        image
            .rgba
            .chunks_exact(4 * WIDTH)
            .map(|row| {
                let green = |x: usize| f64::from(row[4 * x + 1]);
                green(edge + 2) - green(edge - 3)
            })
            .sum::<f64>()
            / PATCH as f64
    };
    let reference = edge_contrast(0.0);
    let ratio = edge_contrast(100.0) / reference;
    println!("{cfa} edge contrast retained {:.1}%", ratio * 100.0);
    assert!(reference > 50.0 && (0.95..=1.05).contains(&ratio));
}

// Same native-pixel residual as the flat-luma column of score_lightroom_nr.py.
fn flat_residual(image: &RenderedImage) -> f64 {
    let luma = |i: usize| {
        let p = &image.rgba[i * 4..];
        0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
    };
    let mut energy = 0.0;
    for y in MARGIN..PATCH - MARGIN {
        for x in MARGIN..PATCH - MARGIN {
            let i = y * WIDTH + x;
            let mean = (luma(i - 1) + luma(i + 1) + luma(i - WIDTH) + luma(i + WIDTH)) / 4.0;
            energy += (luma(i) - mean).powi(2);
        }
    }
    energy.sqrt() / (PATCH - 2 * MARGIN) as f64
}

#[test]
fn candidate_reduces_correlated_noise_without_erasing_texture() {
    let renderer = CpuRenderer::default();
    for cfa in ["RGGB", XTRANS] {
        // Keep the high-pass residual measurable after 6x6 block averaging
        // and eight-bit quantization. Use the 24 px grating because the 6 px
        // grating spans exactly one 6x6 averaging window.
        let mut raw = noisy_chart(if cfa == XTRANS { 410.0 } else { 150.0 });
        raw.metadata.cfa_pattern = cfa.into();
        let head = renderer
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let render = |amount| render_luma_working(&renderer, &head, &raw, &manual(amount)).unwrap();
        let base = render(0.0);
        let flat = flat_residual(&base);
        let [_, _, coarse] = measure(&base);
        assert!(flat > 0.5 && coarse > 1.0);
        let mut previous = 1.0;
        for amount in [25.0, 50.0, 75.0, 100.0] {
            let output = render(amount);
            let ratio = flat_residual(&output) / flat;
            let contrast = measure(&output)[2] / coarse;
            println!(
                "{cfa} {amount:3}: residual {:.1}%, contrast {:.1}%",
                ratio * 100.0,
                contrast * 100.0
            );
            assert!(ratio < previous, "noise should fall at {amount}");
            assert!(contrast > 0.70, "lost 24 px structure at {amount}");
            previous = ratio;
        }
        assert!(previous < if cfa == XTRANS { 0.55 } else { 0.15 });
    }
}

#[test]
fn candidate_regions_match_full_frame_and_require_manual_full_resolution() {
    let renderer = CpuRenderer::default();
    let mut raw = chart();
    raw.metadata.wb_coeffs = [1.4, 1.0, 1.15, 1.0];
    let mut settings = manual(70.0);
    settings.sharpen = Sharpen::default();
    let render = |s: &DevelopSettings, p| render_luma_candidate(&renderer, &raw, s, &p);
    let full = render(&settings, RenderParams::full()).unwrap().image;
    let head = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    assert_eq!(
        full,
        render_luma_working(&renderer, &head, &raw, &settings).unwrap()
    );
    for (x, y, w, h) in [
        (21, 19, 192, 88),
        (0, 3, 40, 74),
        (WIDTH - 3, PATCH - 2, 3, 2),
    ] {
        let crop = render(&settings, RenderParams::for_region(x, y, w, h))
            .unwrap()
            .image;
        assert_eq!((crop.width, crop.height), (w, h));
        for (j, row) in crop.rgba.chunks_exact(w * 4).enumerate() {
            let first = 4 * ((y + j) * WIDTH + x);
            assert_eq!(row, &full.rgba[first..first + w * 4]);
        }
    }
    assert!(render(&settings, RenderParams::for_max_dim(&raw, 100)).is_err());
    settings.ai_denoise.enabled = true;
    assert!(render(&settings, RenderParams::full()).is_err());
}

// Compare a Fit render with the native version at the same Detail setting.
// Use area means in linear light and exclude incomplete sensor-edge blocks.
fn fit_error(native: &RenderedImage, fit: &RenderedImage, ds: usize) -> f64 {
    let y = |im: &RenderedImage, x: usize, y: usize| {
        let i = (y * im.width + x) * 4;
        let channel = |c: usize| f64::from(color::srgb_linearize(f32::from(im.rgba[i + c]) / 255.));
        (channel(0) + 2. * channel(1) + channel(2)) * 0.25
    };
    let mut error = 0.;
    for j in 1..fit.height - 1 {
        for i in 1..fit.width - 1 {
            let mut sum = 0.;
            for dy in 0..ds {
                for dx in 0..ds {
                    sum += y(native, i * ds + dx, j * ds + dy);
                }
            }
            error += (y(fit, i, j) - sum / (ds * ds) as f64).powi(2);
        }
    }
    (error / ((fit.width - 2) * (fit.height - 2)) as f64).sqrt()
}

#[test]
fn maximum_luminance_tracks_native_detail_below_the_midpoint() {
    let cpu = CpuRenderer::default();
    for (cfa, edge) in [
        ("RGGB", false),
        ("RGGB", true),
        (XTRANS, false),
        (XTRANS, true),
    ] {
        let mut raw = chart();
        raw.metadata.cfa_pattern = cfa.into();
        raw.metadata.black_levels = vec![0.; cfa.len()];
        let mut s = manual(100.);
        plain_v2(&mut s);
        s.color_nr = 0.;
        s.edge_demosaic = edge;
        let draw = |downsample| {
            let p = RenderParams {
                downsample,
                region: None,
            };
            let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
            [0., 25., 50., 100.].map(|luma_detail| {
                let edit = DevelopSettings {
                    luma_detail,
                    ..s.clone()
                };
                cpu.render_working(&head, &raw, &edit, None).unwrap()
            })
        };
        let native = draw(1);
        for ds in [2, 3, 4, 6, 8] {
            let fit = draw(ds);
            if ds == 2 {
                let noise = fit.each_ref().map(|im| measure(im)[0]);
                assert!(
                    noise.windows(2).all(|pair| pair[0] < pair[1]),
                    "{cfa} edge={edge} {noise:?}"
                );
            }
            // The edge-aware X-Trans preview already leaves room for Detail.
            if cfa == XTRANS && edge {
                continue;
            }
            for i in 0..2 {
                // At Luminance 100 these settings used to show Detail 50. Low
                // Detail now changes the native image very little, so a tie
                // within 2% is fine.
                let before = fit_error(&native[i], &fit[2], ds);
                let after = fit_error(&native[i], &fit[i], ds);
                assert!(
                    after < 1.02 * before,
                    "{cfa} edge={edge} 1/{ds} Detail {}: {before} -> {after}",
                    i * 25
                );
            }
        }
    }
}

#[test]
fn zz_probe() {
    let renderer = CpuRenderer::default();
    let raw = chart();
    let render = |s: &DevelopSettings| {
        renderer
            .render(&raw, s, &RenderParams::full())
            .unwrap()
            .image
    };
    let base = measure(&render(&manual(0.)));
    let old = measure(&render(&manual(50.)));
    println!("PROBE v1 off {base:?} v1 50 {old:?}");
    for (fine, sharp) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut row = String::new();
        for amount in [0., 10., 25., 50., 75., 100.] {
            let mut e = manual(amount);
            plain_v2(&mut e);
            e.set_edge_demosaic(fine);
            e.float_sharpen = sharp;
            let [sd, a, b] = measure(&render(&e));
            row += &format!(
                " {amount}: {sd:.2}/{:.0}%/{:.0}%",
                100. * a / base[1],
                100. * b / base[2]
            );
        }
        println!("PROBE fine {fine} sharp {sharp}{row}");
    }
}
