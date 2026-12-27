//! Synthetic, repeatable sharpening checks. Run with --nocapture to see
//! edge slope, halo, noise and ramp errors in display code values.
use rpe_core::test_support::plain_v2;
use rpe_core::{
    color, export, CpuRenderer, DecodedRaw, DevelopSettings, ExportFormat, LocalAdjustments, Mask,
    MaskComponent, MaskGeometry, ProcessVersion, Profile, RenderParams, RenderedImage, Renderer,
    Sharpen,
};
use std::sync::atomic::AtomicBool;

const W: usize = 384;
const H: usize = 288;

fn scene(mut sample: impl FnMut(usize, usize) -> f32) -> DecodedRaw {
    let samples = (0..W * H)
        .map(|i| (color::srgb_linearize(sample(i % W, i / W)) * 65535.).round() as u16)
        .collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Sharpen","orientation":"Normal","width":W,"height":H,
        "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width: W,
        height: H,
        samples,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn chart() -> DecodedRaw {
    let mut seed = 498u32;
    scene(|x, y| {
        if y < 96 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            0.5 + 0.03 * (seed as f32 / u32::MAX as f32 - 0.5)
        } else if y < 192 {
            // A slightly slanted, soft step across both Bayer and strip phases.
            0.5 + 0.2 * ((x as f32 - 192. - (y as f32 - 128.) / 8.) / 2.0).tanh()
        } else {
            0.4 + 0.2 * x as f32 / W as f32
        }
    })
}

fn settings(amount: f32) -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        float_sharpen: true,
        profile: Profile::Linear,
        sharpen: Sharpen {
            amount,
            ..Default::default()
        },
        color_nr: 0.,
        ..Default::default()
    }
}

fn luma(img: &RenderedImage, x: usize, y: usize) -> f64 {
    let k = 4 * (img.width * y + x);
    let p = &img.rgba[k..k + 3];
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

#[derive(Debug)]
struct Metrics {
    slope: f64,
    halo: f64,
    noise: f64,
    ramp_rms: f64,
}

fn measure(img: &RenderedImage, base: &RenderedImage) -> Metrics {
    let mut slope = 0.;
    let mut halo = 0_f64;
    let mut noise = 0.;
    let mut mean = 0.;
    let mut ramp = 0.;
    for y in 16..80 {
        let p = |x| luma(img, x, y + 96);
        let lo = luma(base, 140, y + 96);
        let hi = luma(base, 240, y + 96);
        let mut peak = 0_f64;
        for x in 160..224 {
            peak = peak.max(p(x + 1) - p(x));
            halo = halo.max(lo - p(x)).max(p(x) - hi);
        }
        slope += peak;
        for x in 32..352 {
            let v = luma(img, x, y);
            noise += v * v;
            mean += v;
            ramp += (luma(img, x, y + 192) - luma(base, x, y + 192)).powi(2);
        }
    }
    let n = 64. * 320.;
    Metrics {
        slope: slope / 64.,
        halo,
        noise: (noise / n - (mean / n).powi(2)).sqrt(),
        ramp_rms: (ramp / n).sqrt(),
    }
}

#[test]
fn edge_slope_noise_halo_and_ramp_error() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let base = render(&settings(0.));
    let stats = |name: &str, s: &DevelopSettings| {
        let m = measure(&render(s), &base);
        println!("{name}: {m:.3?}");
        m
    };
    let off = stats("off", &settings(0.));
    let mut s = settings(100.);
    s.float_sharpen = false;
    let old = stats("legacy", &s);
    s.float_sharpen = true;
    let on = stats("float", &s);
    assert!(on.slope > off.slope + 1. && on.noise > off.noise);
    // Lightroom's default sharpening leaves a halo of this size too (#715).
    assert!(on.halo <= 8.);
    assert!(on.ramp_rms < 0.1 && on.ramp_rms < old.ramp_rms);
    s.sharpen.radius = 0.5;
    let narrow = stats("radius 0.5", &s);
    s.sharpen.radius = 2.;
    let wide = stats("radius 2", &s);
    assert!(wide.slope > narrow.slope);
    s.sharpen.radius = 1.;
    s.sharpen.detail = 0.;
    let low = stats("detail 0", &s);
    s.sharpen.detail = 100.;
    let high = stats("detail 100", &s);
    assert!(high.noise > low.noise && high.slope > low.slope);
    s.sharpen.masking = 35.;
    let masked = stats("masked", &s);
    assert!(masked.noise < high.noise && masked.slope > off.slope);
    s.sharpen.masking = 0.;
    s.luma_nr = 85.;
    let denoised = stats("NR", &s);
    assert!(denoised.noise < high.noise);
    s.sharpen.amount = 150.;
    s.sharpen.radius = 3.;
    let extreme = stats("maximum", &s);
    // Only the defaults were matched to Lightroom. This pins the most extreme
    // combination, so that a change to it is deliberate.
    assert!(extreme.halo <= 80.);
}

#[test]
fn opt_in_preserves_old_edits_and_reveals_sub_code_detail() {
    // A smooth grating stays within one display code through demosaic.
    // Discontinuous bars introduce false color at the Bayer boundaries.
    let raw = scene(|x, _| (127. + 0.30 * (x as f32 * std::f32::consts::TAU / 8.).cos()) / 255.);
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let mut s = settings(150.);
    s.sharpen.detail = 100.;
    s.sharpen.radius = 2.;
    let text = s.to_json().unwrap();
    assert_eq!(DevelopSettings::from_json(&text).unwrap(), s);
    let fine = render(&s);
    s.float_sharpen = false;
    let old = s.to_json().unwrap();
    assert!(!old.contains("float_sharpen"));
    assert_eq!(DevelopSettings::from_json(&old).unwrap(), s);
    let legacy = render(&s);
    let contrast = |img: &RenderedImage| {
        let mut lo = 255_f64;
        let mut hi = 0_f64;
        for x in 32..352 {
            let v = luma(img, x, 64);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        hi - lo
    };
    println!(
        "sub-code contrast legacy {:.3}, float {:.3}",
        contrast(&legacy),
        contrast(&fine)
    );
    assert_eq!(contrast(&render(&settings(0.))), 0.);
    assert_eq!(contrast(&legacy), 0.);
    assert!(contrast(&fine) > 0.5);
    s.process_version = ProcessVersion::V1;
    let before = render(&s);
    s.float_sharpen = true;
    assert_eq!(before, render(&s));
}

fn right_half(strength: f32) -> Mask {
    Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.5, 0.],
            max: [1., 1.],
            feather: 0.,
        })],
        adjustments: LocalAdjustments {
            sharpness: strength,
            ..Default::default()
        },
        invert: false,
        opacity: 1.,
    }
}

#[test]
fn preview_radius_tracks_source_pixels_including_subpixel_blurs() {
    let cpu = CpuRenderer::default();
    let line = |ds: usize, radius: f32, amount: f32| {
        // Each source block is constant, so both scales see exactly the
        // same edge in working pixels despite different sensor radii.
        let raw = scene(|x, _| 0.5 + 0.20 * ((x as f32 / ds as f32).floor() - 36.).tanh());
        let mut s = settings(amount);
        s.sharpen.radius = radius;
        let image = cpu
            .render(
                &raw,
                &s,
                &RenderParams {
                    downsample: ds,
                    region: None,
                },
            )
            .unwrap()
            .image;
        (24..48).map(|x| luma(&image, x, 10)).collect::<Vec<_>>()
    };
    let off = line(2, 1., 0.);
    for radius in [0.5, 1., 1.5] {
        let half = line(2, radius, 145.);
        let quarter = line(4, radius * 2., 145.);
        for (a, b) in half.iter().zip(&quarter) {
            assert!((a - b).abs() <= 1.);
        }
        assert_ne!(off, half);
    }
    assert_ne!(line(4, 1., 145.), line(4, 2., 145.));
}

#[test]
fn local_coverage_overlay_and_cancellation() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    for ds in [1, 2, 4] {
        let head = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample: ds,
                    region: None,
                },
                None,
            )
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let overlay = |s: &DevelopSettings| cpu.render_sharpen_mask(&head, &raw, s, None).unwrap();
        let mut s = settings(0.);
        let base = render(&s);
        assert!(overlay(&s)
            .rgba
            .chunks_exact(4)
            .all(|p| p == [0, 0, 0, 255]));
        s.masks.push(right_half(100.));
        let local = render(&s);
        for (a, b) in base
            .rgba
            .chunks_exact(4 * base.width)
            .zip(local.rgba.chunks_exact(4 * base.width))
        {
            assert_eq!(&a[..2 * base.width], &b[..2 * base.width]);
        }
        assert!(local != base, "missing local capture sharpening at 1/{ds}");
        s.sharpen.amount = 125.;
        assert!(overlay(&s).rgba.chunks_exact(4).all(|p| p == [255; 4]));
        s.sharpen.masking = 32.;
        let weights = overlay(&s);
        let global = render(&s);
        assert!(global != local);
        assert!(weights.rgba.chunks_exact(4).any(|p| p[0] > 128));
        assert!(weights.rgba.chunks_exact(4).any(|p| p[0] == 0));
        for (i, p) in weights.rgba.chunks_exact(4).enumerate() {
            assert_eq!(p, [p[0], p[0], p[0], 255]);
            if p[0] == 0 {
                let k = 4 * i;
                // A fractional mask can round to black but still nudge a
                // near-half-code channel through its quantization threshold.
                assert!(global.rgba[k..k + 4]
                    .iter()
                    .zip(&local.rgba[k..k + 4])
                    .all(|(&a, &b)| a.abs_diff(b) <= 1));
            }
        }
        let stop = AtomicBool::new(true);
        assert!(cpu.render_working(&head, &raw, &s, Some(&stop)).is_none());
        assert!(cpu
            .render_sharpen_mask(&head, &raw, &s, Some(&stop))
            .is_none());
    }
}

#[test]
fn stacked_sharpening_agrees_across_strips_regions_cached_heads_and_export() {
    check_stacked_sharpening(true, false);
    check_stacked_sharpening(false, false);
    check_stacked_sharpening(false, true);
}

fn coarse_chart() -> DecodedRaw {
    let mut raw = chart();
    raw.metadata.white_level = 4095;
    for sample in &mut raw.samples {
        *sample >>= 4;
    }
    raw
}

fn check_stacked_sharpening(precision: bool, coarse: bool) {
    let raw = if coarse { coarse_chart() } else { chart() };
    let cpu = CpuRenderer::default();
    let mut s = settings(120.);
    s.float_sharpen = precision;
    s.bounded_sharpen = !precision;
    s.smooth_low_bit_edges = coarse;
    s.sharpen_before_output = coarse;
    s.sharpen.masking = 12.;
    s.sharpen.radius = 2.3;
    s.luma_nr = 40.;
    s.color_nr = 25.;
    s.masks = vec![right_half(90.), right_half(55.)];
    s.masks[1].opacity = 0.65;
    for downsample in [1, 2, 3, 4, 6] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let full = cpu.render(&raw, &s, &params).unwrap().image;
        let head = cpu.working_image(&raw, &params, None).unwrap();
        let cached = cpu.render_working(&head, &raw, &s, None).unwrap();
        assert!(full == cached);
        if downsample == 1 {
            let format = ExportFormat::Jpeg { quality: 100 };
            assert_eq!(
                export::encode(&full, format).unwrap(),
                export::encode(&cached, format).unwrap()
            );
        }
        let tile = cpu
            .render(
                &raw,
                &s,
                &RenderParams {
                    downsample,
                    region: Some((156, 72, 120, 144)),
                },
            )
            .unwrap()
            .image;
        for y in 0..tile.height {
            let start = 4 * ((72 / downsample + y) * full.width + 156 / downsample);
            let row = 4 * tile.width;
            assert_eq!(
                &full.rgba[start..start + row],
                &tile.rgba[y * row..(y + 1) * row],
                "scale 1/{downsample} row {y}"
            );
        }
    }
}

#[test]
fn upgraded_byte_sharpening_rounds_without_creating_clipped_channels() {
    let cpu = CpuRenderer::default();
    let mut raw = scene(|x, y| {
        let step = [0.012, 0.51, 0.93, 0.23, 0.055, 0.985, 0.12, 0.76];
        step[(x / 8 + y / 23) % step.len()]
    });
    raw.metadata.wb_coeffs = [1.15, 1., 1.05, 1.];
    let mut edit = DevelopSettings::default();
    assert!(plain_v2(&mut edit));
    edit.set_profile(Profile::Linear);
    edit.color_nr = 0.;
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    edit.sharpen.amount = 0.;
    let base = render(&edit);
    edit.sharpen.amount = 0.001;
    assert!(render(&edit) == base);
    let mut old = edit.clone();
    old.bounded_sharpen = false;
    let saved = old.to_json().unwrap();
    assert!(!saved.contains("bounded_sharpen"));
    let mut old = DevelopSettings::from_json(&saved).unwrap();
    assert!(!plain_v2(&mut old));
    assert!(render(&old) != base);
    for local in [false, true] {
        edit.sharpen.amount = if local { 0. } else { 100. };
        if local {
            edit.masks = vec![right_half(100.)];
        }
        old = edit.clone();
        old.bounded_sharpen = false;
        let legacy = render(&old);
        let current = render(&edit);
        let mut avoided = [0; 2];
        let mut changed = 0;
        for ((src, dst), prior) in base
            .rgba
            .chunks_exact(4)
            .zip(current.rgba.chunks_exact(4))
            .zip(legacy.rgba.chunks_exact(4))
        {
            let delta = i16::from(dst[0]) - i16::from(src[0]);
            changed += usize::from(delta != 0);
            for k in 0..3 {
                assert_eq!(i16::from(dst[k]) - i16::from(src[k]), delta);
                for (j, edge) in [0, 255].into_iter().enumerate() {
                    if src[k] != edge {
                        assert_ne!(dst[k], edge);
                        avoided[j] += usize::from(prior[k] == edge);
                    }
                }
            }
        }
        assert!(
            changed > 1000 && avoided.iter().all(|&n| n > 0),
            "{local} {changed} {avoided:?}"
        );
        for s in [&mut old, &mut edit] {
            s.float_sharpen = true;
        }
        assert!(render(&old) == render(&edit));
        for s in [&mut old, &mut edit] {
            s.process_version = ProcessVersion::V1;
        }
        assert!(render(&old) == render(&edit));
        edit.process_version = ProcessVersion::V2;
        edit.v2_minor = rpe_core::V2Minor::LATEST;
        edit.float_sharpen = false;
    }
}

#[test]
fn coarse_standard_sharpening_reaches_masks_and_output_before_rounding() {
    let raw = coarse_chart();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let mut s = DevelopSettings::default();
    assert!(plain_v2(&mut s));
    s.color_nr = 0.;
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let overlay = |s: &DevelopSettings| cpu.render_sharpen_mask(&head, &raw, s, None).unwrap();
    s.sharpen.amount = 0.;
    let base = render(&s);
    assert!(overlay(&s)
        .rgba
        .chunks_exact(4)
        .all(|p| p == [0, 0, 0, 255]));
    s.masks.push(right_half(85.));
    let local = render(&s);
    assert!(local != base);
    for (a, b) in local
        .rgba
        .chunks_exact(4 * W)
        .zip(base.rgba.chunks_exact(4 * W))
    {
        assert_eq!(&a[..2 * W], &b[..2 * W]);
    }
    s.sharpen.amount = 85.;
    s.sharpen.masking = 28.;
    let weight = overlay(&s);
    assert!(weight.rgba.chunks_exact(4).any(|p| p[0] > 128));
    assert!(weight.rgba.chunks_exact(4).any(|p| p[0] == 0));
    let full = render(&s);
    let identity = |src: &[f32], dst: &mut [f32]| {
        dst.copy_from_slice(src);
        Ok(())
    };
    let managed = cpu
        .render_working_with_output(&head, &raw, &s, Some(&identity), None)
        .unwrap()
        .unwrap();
    assert!(full == managed);
    assert!(full != local);
    let mut saved = s.clone();
    saved.smooth_low_bit_edges = false;
    assert!(render(&saved) != full);
    for (before, after) in base.rgba.iter().zip(&full.rgba) {
        if *before != 0 && *before != 255 {
            assert!(*after != 0 && *after != 255);
        }
    }
    s.float_sharpen = true;
    saved.float_sharpen = true;
    assert!(render(&s) == render(&saved));
    s.process_version = ProcessVersion::V1;
    saved.process_version = ProcessVersion::V1;
    assert!(render(&s) == render(&saved));
}
