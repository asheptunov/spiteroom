//! Scale-aware manual NR on the same noisy sensor values at 1:1 and fit (#491).
use rpe_core::{
    color,
    render::{preview_nr, render_luma_candidate},
    CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, Profile, RenderParams, RenderedImage,
    Sharpen, WorkingImage,
};
use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

const W: usize = 288;
const H: usize = 192;

fn scene() -> DecodedRaw {
    scene_size(W, H)
}

fn scene_size(width: usize, height: usize) -> DecodedRaw {
    let mut seed = 491_u32;
    let samples = (0..width * height)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let x = i % width;
            let y = i / width;
            let noise = (seed % 301) as i32 - 150;
            let base = if x < width / 2 { 900 } else { 1750 };
            let color = match (x % 2, y % 2) {
                (0, 0) => 200,
                (1, 1) => -200,
                _ => 0,
            };
            let tint = if x < width / 2 { color } else { -color };
            (base + tint + noise) as u16
        })
        .collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make": "Synthetic", "model": "RGGB", "orientation": "Normal",
        "width": width, "height": height, "cfa_pattern": "RGGB", "bits_per_sample": 12,
        "white_level": 4095, "black_levels": ([0.0; 4]), "wb_coeffs": ([1.0; 4]),
        "color_matrix": color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width,
        height,
        samples,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn manual(luma_nr: f32, color_nr: f32) -> DevelopSettings {
    DevelopSettings {
        // Keep the render tail fixed. Apply the preview helper explicitly,
        // exactly once, to isolate its effect from other process changes.
        process_version: ProcessVersion::V1,
        profile: Profile::Linear,
        color_nr,
        luma_nr,
        sharpen: Sharpen {
            amount: 0.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn components([r, g, b]: [f32; 3]) -> [f32; 3] {
    let y = (r + 2.0 * g + b) * 0.25;
    [y, r - y, b - y]
}

// Compare preview pixels to area averages of the full-size render in linear
// light. Separate luma from chroma so each slider must earn its own gain.
fn error(full: &RenderedImage, preview: &RenderedImage, ds: usize) -> (f64, f64) {
    let rgb = |image: &RenderedImage, x, y| {
        let i = (y * image.width + x) * 4;
        std::array::from_fn(|c| color::srgb_linearize(f32::from(image.rgba[i + c]) / 255.0))
    };
    let mut luma = 0.0;
    let mut chroma = 0.0;
    for y in 0..preview.height {
        for x in 0..preview.width {
            let mut mean = [0.0; 3];
            for dy in 0..ds {
                for dx in 0..ds {
                    let pixel: [f32; 3] = rgb(full, x * ds + dx, y * ds + dy);
                    for (s, v) in mean.iter_mut().zip(pixel) {
                        *s += v;
                    }
                }
            }
            let [a, b, c] = components(mean.map(|v| v / (ds * ds) as f32));
            let [u, v, w] = components(rgb(preview, x, y));
            luma += f64::from(a - u).powi(2);
            chroma += f64::from(b - v).powi(2) + f64::from(c - w).powi(2);
        }
    }
    let n = (preview.height * preview.width) as f64;
    ((luma / n).sqrt(), (chroma / (2.0 * n)).sqrt())
}

#[test]
fn preview_tracks_reduced_full_render() {
    let raw = scene();
    let renderer = CpuRenderer::default();
    for settings in [manual(100.0, 25.0), manual(0.0, 100.0), manual(50.0, 12.5)] {
        let full = render_luma_candidate(&renderer, &raw, &settings, &RenderParams::full())
            .unwrap()
            .image;
        for ds in [2, 3, 4, 6, 8] {
            let params = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = renderer.working_image(&raw, &params, None).unwrap();
            let render = |image: &WorkingImage| {
                renderer
                    .render_working(image, &raw, &settings, None)
                    .unwrap()
            };
            let preview = preview_nr::prepare(&head, &raw, &settings, None).unwrap();
            let (y0, c0) = error(&full, &render(&head), ds);
            let (y, c) = error(&full, &render(&preview), ds);
            println!(
                "L{}/C{}, 1/{ds}: Y RMS {y0:.5} -> {y:.5}, chroma {c0:.5} -> {c:.5}",
                settings.luma_nr, settings.color_nr
            );
            if settings.luma_nr > 0.0 {
                assert!(y < y0, "1/{ds} luma");
            }
            assert!(c < 0.75 * c0, "1/{ds} chroma");
        }
    }
}

#[test]
fn strong_color_only_edge_survives_maximum_smoothing() {
    let mut raw = scene();
    // Swap R and B around a common green value without changing luminance.
    for (i, sample) in raw.samples.iter_mut().enumerate() {
        let tint = if i % W < W / 2 { 700 } else { -700 };
        *sample = match (i % 2, (i / W) % 2) {
            (0, 0) => 1200 + tint,
            (1, 1) => 1200 - tint,
            _ => 1200,
        } as u16;
    }
    for ds in [2, 4, 8] {
        let head = CpuRenderer::default()
            .working_image(
                &raw,
                &RenderParams {
                    downsample: ds,
                    region: None,
                },
                None,
            )
            .unwrap();
        let preview = preview_nr::prepare(&head, &raw, &manual(100.0, 100.0), None).unwrap();
        assert_ne!(head.camera_rgb()[0], head.camera_rgb()[head.width - 1]);
        for (&actual, &expected) in preview.camera_rgb().iter().zip(head.camera_rgb()) {
            for (a, e) in actual.into_iter().zip(expected) {
                assert!((a - e).abs() < 1e-6, "1/{ds} chroma bleed");
            }
        }
    }
}

#[test]
fn preview_separates_color_luminance_and_bypasses_ai() {
    let raw = scene();
    let renderer = CpuRenderer::default();
    let params = RenderParams {
        downsample: 2,
        region: None,
    };
    let head = renderer.working_image(&raw, &params, None).unwrap();
    let filter = |s: &DevelopSettings| preview_nr::prepare(&head, &raw, s, None).unwrap();
    assert!(matches!(filter(&manual(0.0, 0.0)), Cow::Borrowed(_)));
    let mut s = manual(60.0, 100.0);
    let luminance = filter(&manual(60.0, 0.0));
    let color = filter(&manual(0.0, 100.0));
    let both = filter(&s);
    assert_ne!(head.camera_rgb(), luminance.camera_rgb());
    assert_ne!(head.camera_rgb(), color.camera_rgb());
    for i in 0..head.camera_rgb().len() {
        let channels = |w: &WorkingImage| components(w.camera_rgb()[i]);
        let [y, r, b] = channels(&both);
        let [y0, r0, b0] = channels(&head);
        assert!((channels(&color)[0] - y0).abs() < 1e-6);
        assert!((channels(&luminance)[1] - r0).abs() < 1e-6);
        assert!((channels(&luminance)[2] - b0).abs() < 1e-6);
        assert!((channels(&luminance)[0] - y).abs() < 1e-6);
        assert!((channels(&color)[1] - r).abs() < 1e-6);
        assert!((channels(&color)[2] - b).abs() < 1e-6);
    }
    assert!(preview_nr::prepare(&head, &raw, &s, Some(&AtomicBool::new(true))).is_none());
    let full = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    assert!(matches!(
        preview_nr::prepare(&full, &raw, &s, None),
        Some(Cow::Borrowed(_))
    ));
    s.ai_denoise.enabled = true;
    assert!(matches!(filter(&s), Cow::Borrowed(_)));
    assert_eq!(preview_nr::support(&s, 2), 0);
}

#[test]
fn warmed_v2_sliders_and_concurrent_readers_match_fresh_previews() {
    let raw = scene();
    let cpu = CpuRenderer::default();
    for downsample in [2, 3, 4, 7] {
        let head = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample,
                    region: None,
                },
                None,
            )
            .unwrap();
        let render = |working: &WorkingImage, s: &DevelopSettings| {
            cpu.render_working(working, &raw, s, None).unwrap()
        };
        let check = |(luma, color, detail, contrast)| {
            let settings = DevelopSettings {
                process_version: ProcessVersion::V2,
                v2_minor: rpe_core::V2Minor::LATEST,
                luma_detail: detail,
                luma_contrast: contrast,
                ..manual(luma, color)
            };
            let actual = render(&head, &settings);
            // An uncached, materialized RGB preview is the reference for the
            // lazy blend, including a zero-amount channel and both fine bands.
            let cold = head.clone();
            let prepared = preview_nr::prepare(&cold, &raw, &settings, None).unwrap();
            let expected = render(
                &prepared,
                &DevelopSettings {
                    color_nr: 0.,
                    luma_nr: 0.,
                    ..settings
                },
            );
            assert_eq!(actual.rgba, expected.rgba);
        };
        check((0., 25., 50., 0.));
        check((55., 12.5, 25., 60.));
        check((100., 0., 90., 15.));
        rayon::join(
            || check((70., 75., 50., 0.)),
            || check((20., 100., 70., 45.)),
        );
        check((0., 0., 50., 0.));
    }
}

#[test]
fn large_color_drag_survives_cancellation_and_matches_an_uncached_preview() {
    // 1600×900 at 1/2 needs 16 bytes per pixel before the final color
    // pass. The 32 MiB limit cuts its eight-byte deltas inside a row.
    let raw = scene_size(3200, 1800);
    let cpu = CpuRenderer::default();
    let params = RenderParams {
        downsample: 2,
        region: None,
    };
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let mut s = manual(50., 25.);
    s.upgrade_process();
    s.luma_detail = 72.;
    for amount in [25., 50.] {
        s.color_nr = amount;
        cpu.render_working(&head, &raw, &s, None).unwrap();
    }
    s.color_nr = 60.;
    assert!(cpu
        .render_working(&head, &raw, &s, Some(&AtomicBool::new(true)))
        .is_none());
    let warm = cpu.render_working(&head, &raw, &s, None).unwrap();
    let cold = cpu.render_working(&head.clone(), &raw, &s, None).unwrap();
    assert!(warm == cold);
}

#[test]
fn cached_manual_preview_survives_cancellation_and_ai_plate_replacement() {
    let raw = scene();
    let cpu = CpuRenderer::default();
    let params = RenderParams {
        downsample: 3,
        region: None,
    };
    let mut head = cpu.working_image(&raw, &params, None).unwrap();
    let settings = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        ..manual(95., 25.)
    };
    let render =
        |h: &WorkingImage, s: &DevelopSettings| cpu.render_working(h, &raw, s, None).unwrap();
    let manual_preview = render(&head, &settings);
    assert!(cpu
        .render_working(&head, &raw, &settings, Some(&AtomicBool::new(true)))
        .is_none());
    let mut ai = settings.clone();
    ai.ai_denoise.enabled = true;
    ai.ai_denoise.amount = 100.;
    let mut previous = manual_preview.clone();
    for pixel in [[65535, 0, 0], [0, 0, 65535]] {
        let plate = rpe_core::AiPlate::new(
            head.width,
            head.height,
            vec![pixel; head.width * head.height],
        )
        .unwrap();
        assert!(cpu.set_ai_plate(&mut head, Some(plate)));
        let current = render(&head, &ai);
        assert_ne!(current, previous);
        assert_eq!(current, render(&head.clone(), &ai));
        assert_eq!(manual_preview, render(&head, &settings));
        previous = current;
    }
    assert!(cpu.set_ai_plate(&mut head, None));
    assert_eq!(manual_preview, render(&head, &settings));
}

#[test]
fn preview_halo_preserves_region_interior() {
    let raw = scene();
    let renderer = CpuRenderer::default();
    let settings = manual(85.0, 25.0);
    let ds = 3;
    let halo = preview_nr::support(&settings, ds);
    let filtered = |region| {
        let params = RenderParams {
            downsample: ds,
            region,
        };
        let head = renderer.working_image(&raw, &params, None).unwrap();
        preview_nr::prepare(&head, &raw, &settings, None)
            .unwrap()
            .into_owned()
    };
    let full = filtered(None);
    let (x, y, w, h) = (27, 22, 39, 18);
    let crop = filtered(Some((
        (x - halo) * ds,
        (y - halo) * ds,
        (w + 2 * halo) * ds,
        (h + 2 * halo) * ds,
    )));
    for j in 0..h {
        let from = (j + halo) * crop.width + halo;
        let to = (y + j) * full.width + x;
        assert_eq!(
            &crop.camera_rgb()[from..from + w],
            &full.camera_rgb()[to..to + w]
        );
    }
}

#[test]
fn low_detail_at_max_luminance_keeps_cache_masks_and_padding_in_sync() {
    use rpe_core::{Mask, MaskGeometry, Renderer};
    let raw = scene();
    let cpu = CpuRenderer::default();
    let mut s = manual(100., 0.);
    s.upgrade_process();
    s.luma_detail = 0.;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.15, 0.12],
        max: [0.83, 0.85],
        feather: 0.2,
    });
    mask.opacity = 0.55;
    mask.adjustments.noise = 43.;
    mask.adjustments.blend_noise = true;
    for downsample in [2, 3, 4, 6] {
        let p = RenderParams {
            downsample,
            region: None,
        };
        let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
        let draw = |edit: &DevelopSettings| cpu.render_working(&head, &raw, edit, None).unwrap();
        for overlay in [false, true] {
            let mut edit = s.clone();
            if overlay {
                edit.masks.push(mask.clone());
            }
            // Cold one-shot and warm cached renders must read the same
            // neighbors. The crop edges exercise the extra pixel of support.
            let area = RenderParams {
                region: Some((72, 48, 96, 72)),
                ..p
            };
            let mut previous = None;
            for detail in [50., 0., 25., 75.] {
                edit.luma_detail = detail;
                let full = draw(&edit);
                assert!(previous.as_ref() != Some(&full));
                let crop = cpu.render(&raw, &edit, &area).unwrap().image;
                for (y, row) in crop.rgba.chunks_exact(crop.width * 4).enumerate() {
                    let i = ((48 / downsample + y) * full.width + 72 / downsample) * 4;
                    assert_eq!(row, &full.rgba[i..i + row.len()]);
                }
                previous = Some(full);
            }
        }
        let stopped = AtomicBool::new(true);
        assert!(cpu
            .render_working(&head, &raw, &s, Some(&stopped))
            .is_none());
        for ai in [false, true] {
            let mut bypass = s.clone();
            bypass.ai_denoise.enabled = ai;
            if !ai {
                bypass.luma_nr = 0.;
            }
            let off = draw(&bypass);
            bypass.luma_detail = 50.;
            assert!(off == draw(&bypass));
        }
    }
}

// Keep the phase fixed in preview pixels. The dark patch has four-pixel
// stripes, the bright patch is a checkerboard at the sampling limit.
#[test]
fn low_detail_keeps_edges_and_does_not_reverse_grain_near_maximum_luminance() {
    let cpu = CpuRenderer::default();
    for downsample in [2, 3, 4, 6, 8] {
        let mut raw = scene_size(64 * downsample, 32 * downsample);
        let phase = |x: usize, y: usize| {
            if x < 32 {
                x % 4 < 2
            } else {
                (x + y).is_multiple_of(2)
            }
        };
        for (i, p) in raw.samples.iter_mut().enumerate() {
            let x = i % raw.width / downsample;
            let y = i / raw.width / downsample;
            let base = if x < 32 { 800 } else { 2500 };
            *p = if phase(x, y) { base + 8 } else { base - 8 };
        }
        let mut edit = manual(100., 0.);
        edit.upgrade_process();
        let params = RenderParams {
            downsample,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &params, &edit, None)
            .unwrap();
        let mut previous = [f32::INFINITY; 5];
        for amount in [95., 98., 99., 100.] {
            edit.luma_nr = amount;
            let mut last = 0.;
            for (index, detail) in [0., 25., 50., 75., 100.].into_iter().enumerate() {
                edit.luma_detail = detail;
                let filtered = preview_nr::prepare(&head, &raw, &edit, None).unwrap();
                let mut contrast = [0.; 2];
                for (i, &pixel) in filtered.camera_rgb().iter().enumerate() {
                    let (x, y) = (i % 64, i / 64);
                    let patch = usize::from(x >= 32);
                    let base = if patch == 0 { 800. } else { 2500. };
                    let signal = components(pixel)[0] * 4095. - base;
                    assert!(signal.abs() <= 8.001, "overshoot at {x},{y}");
                    if (6..26).contains(&(x % 32)) && (6..26).contains(&y) {
                        contrast[patch] += if phase(x, y) { signal } else { -signal };
                    }
                }
                let stripe = contrast[0] / 400.;
                assert!(contrast[1] / 400. >= -0.001, "checkerboard reversed");
                assert!(
                    stripe > last,
                    "1/{downsample} L{amount} D{detail}: {last} -> {stripe}"
                );
                assert!(stripe <= previous[index] + 0.001);
                if amount == 100. {
                    assert!(previous[index] - stripe < 0.1);
                }
                last = stripe;
                previous[index] = stripe;
            }
        }
    }
}
