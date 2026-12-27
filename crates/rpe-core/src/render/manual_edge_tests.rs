use super::*;
use crate::develop::{LocalAdjustments, MaskComponent, MaskGeometry};
use crate::render::tests::{synth_raw, XTRANS};

const W: usize = 384;
const H: usize = 128;

fn texture(x: usize, y: usize) -> f32 {
    let period = match x / H {
        0 => return 0.,
        1 => 6.,
        _ => 24.,
    };
    (std::f32::consts::TAU * (x as f32 + y as f32 * 0.25) / period).cos()
}

// A dark flat and two slanted gratings with independent photosite noise.
// Values are arbitrary 12-bit codes and make no camera calibration claim.
fn chart() -> DecodedRaw {
    chart_at(200., 65., 40.)
}

fn chart_at(mean: f32, amplitude: f32, contrast: f32) -> DecodedRaw {
    let mut state = 490_u32;
    let samples: Vec<_> = (0..W * H)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let noise = amplitude * (2. * state as f32 / u32::MAX as f32 - 1.);
            (mean + contrast * texture(i % W, i / W) + noise).round() as u16
        })
        .collect();
    let mut raw = synth_raw(W, H, 4095, [1.; 4], None, |x, y| samples[y * W + x]);
    raw.metadata.cfa_pattern = XTRANS.into();
    raw.metadata.black_levels = vec![0.; 36];
    raw
}

fn settings() -> DevelopSettings {
    let mut s = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: crate::V2Minor::LATEST,
        edge_demosaic: true,
        color_nr: 100.,
        luma_nr: 100.,
        ..Default::default()
    };
    s.sharpen.amount = 0.;
    s
}

#[test]
fn edge_x_trans_reduces_dark_flat_variation_and_keeps_coherent_detail() {
    check_chart(chart(), false, 0.90, [0.15, 0.80]);
}

#[test]
fn mottling_filter_reduces_dark_noise_but_preserves_faint_gratings() {
    check_chart(chart_at(100., 35., 20.), true, 0.94, [0.97; 2]);
    check_chart(chart_at(50., 16., 3.2), true, 1., [0.95; 2]);
}

fn check_chart(raw: DecodedRaw, revised: bool, flat_bound: f32, texture_bounds: [f32; 2]) {
    check_filter(
        raw,
        dct::Spectrum::EdgeXTrans,
        revised,
        flat_bound,
        texture_bounds,
    );
}

fn bayer_chart() -> DecodedRaw {
    let mut raw = chart_at(58., 34., 13.);
    raw.metadata.cfa_pattern = "RGGB".into();
    raw.metadata.black_levels = vec![0.; 4];
    raw
}

#[test]
fn bayer_shadows_keep_coherent_detail_and_lose_broad_grain() {
    check_filter(
        bayer_chart(),
        dct::Spectrum::EdgeBayer,
        true,
        0.96,
        [0.97; 2],
    );
}

fn check_filter(
    raw: DecodedRaw,
    filter: dct::Spectrum,
    revised: bool,
    flat_bound: f32,
    texture_bounds: [f32; 2],
) {
    let cpu = CpuRenderer::default();
    let s = settings();
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    let y: Vec<_> = head
        .camera_rgb()
        .iter()
        .map(|p| (p[0] + 2. * p[1] + p[2]) * 0.25)
        .collect();
    let compare = |model, amount, detail, contrast, smooth_mottling| {
        dct::correction(
            &y,
            W,
            (0, 0),
            Luminance {
                amount,
                detail,
                contrast,
                smooth_mottling: smooth_mottling && filter == dct::Spectrum::EdgeXTrans,
                smooth_bayer_shadows: smooth_mottling && filter == dct::Spectrum::EdgeBayer,
            },
            model,
            head.denoise.as_ref().map(|p| p.noise_model()),
            None,
        )
        .unwrap()
    };
    // Leave low settings and explicit detail/contrast retention alone.
    for (amount, detail, contrast) in [(0.5, 0., 0.), (0.6, 0., 0.), (1., 1., 0.), (1., 0., 1.)] {
        assert!(
            compare(filter, amount, detail, contrast, false)
                == compare(filter, amount, detail, contrast, revised)
        );
    }
    let measure = |removed: Vec<f32>| {
        let value = |x: usize, row: usize| y[row * W + x] - removed[row * W + x];
        let mut measures = [0.; 4];
        for row in 16..H - 16 {
            for x in 16..H - 16 {
                for (i, d) in [3, 6].into_iter().enumerate() {
                    measures[i] += (value(x, row) - value(x + d, row)).powi(2);
                }
                for (i, col) in [H + x, 2 * H + x].into_iter().enumerate() {
                    measures[i + 2] += value(col, row) * texture(col, row);
                }
            }
        }
        [
            measures[0].sqrt(),
            measures[1].sqrt(),
            measures[2],
            measures[3],
        ]
    };
    let old = if revised {
        filter
    } else {
        dct::Spectrum::White
    };
    let old = measure(compare(old, 1., 0., 0., false));
    let new = measure(compare(filter, 1., 0., 0., revised));
    let input = measure(vec![0.; y.len()]);
    println!("Dark patch at 3 and 6 px, 6 and 24 px texture, previous {old:?}, current {new:?}");
    for i in 0..2 {
        assert!(old[i] > 0. && new[i] < flat_bound * old[i]);
        // The finer texture is weaker than the noise. Where full strength has
        // already removed it, as Lightroom does, there is nothing to compare.
        if i == 1 || old[2] > 0.1 * input[2] {
            assert!(old[i + 2] > 0. && new[i + 2] > texture_bounds[i] * old[i + 2]);
        }
    }
}

#[test]
fn edge_x_trans_local_and_global_noise_match_inside_native_crops() {
    check_crops(chart_at(100., 35., 20.), 15);
}

#[test]
fn bayer_local_and_global_noise_match_inside_native_crops() {
    check_crops(bayer_chart(), 11);
}

fn check_crops(raw: DecodedRaw, margin: usize) {
    let cpu = CpuRenderer::default();
    let render = |s: &DevelopSettings, p| cpu.render(&raw, s, &p).unwrap().image;
    let global = DevelopSettings {
        smooth_mottling: true,
        smooth_bayer_shadows: true,
        ..settings()
    };
    assert_eq!(support(&raw, &global, 1), margin);
    let off = DevelopSettings {
        luma_nr: 0.,
        ..global.clone()
    };
    let mut local = off.clone();
    local.masks.push(Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.125, 0.],
            max: [1., 1.],
            feather: 0.,
        })],
        adjustments: LocalAdjustments {
            noise: 100.,
            ..Default::default()
        },
        invert: false,
        opacity: 1.,
    });
    let baseline = render(&off, RenderParams::full());
    let filtered = render(&global, RenderParams::full());
    assert_ne!(
        render(&settings(), RenderParams::full()).rgba,
        filtered.rgba
    );
    let masked = render(&local, RenderParams::full());
    assert_ne!(baseline.rgba, filtered.rgba);
    for j in 0..H {
        let a = 4 * j * W;
        let b = a + 4 * (W / 8);
        let c = a + 4 * W;
        assert_eq!(masked.rgba[a..b], baseline.rgba[a..b]);
        assert_eq!(masked.rgba[b..c], filtered.rgba[b..c]);
    }
    for mut s in [global, local] {
        s.float_sharpen = true;
        s.sharpen.amount = 40.;
        let full = render(&s, RenderParams::full());
        for (x, y, w, h) in [(19, 27, 173, 83), (0, 8, 89, 53), (W - 40, H - 26, 40, 26)] {
            let crop = render(&s, RenderParams::for_region(x, y, w, h));
            for (j, row) in crop.rgba.chunks_exact(4 * w).enumerate() {
                let first = 4 * ((y + j) * W + x);
                assert_eq!(row, &full.rgba[first..first + 4 * w]);
            }
        }
    }
}

#[test]
fn edge_x_trans_knee_reuses_the_same_native_window_and_preserves_mask_edges() {
    let mut raw = chart();
    let cpu = CpuRenderer::default();
    let mut s = settings();
    let window = (21, 19, 89, 87);
    let (x, y, w, h) = window;
    let params = viewport::params(&raw, &s, window).unwrap();
    assert_eq!(params.region, Some((x - 11, y - 11, w + 22, h + 22)));
    let head = cpu
        .working_image_for_settings(&raw, &params, &s, None)
        .unwrap();
    let verify = |edit: &DevelopSettings| {
        assert_eq!(viewport::params(&raw, edit, window).unwrap(), params);
        let patch = viewport::render_checked(&cpu, &head, &raw, edit, window, None)
            .unwrap()
            .unwrap();
        let full = cpu.render(&raw, edit, &RenderParams::full()).unwrap().image;
        for (j, row) in patch.rgba.chunks_exact(w * 4).enumerate() {
            let start = ((y + j) * W + x) * 4;
            assert_eq!(row, &full.rgba[start..start + w * 4]);
        }
        patch.rgba
    };
    let mut previous: Option<Vec<u8>> = None;
    for amount in [59., 60., 61.] {
        s.luma_nr = amount;
        let current = verify(&s);
        if let Some(before) = previous {
            assert!(current.iter().zip(before).all(|(a, b)| a.abs_diff(b) <= 1));
        }
        previous = Some(current);
    }
    s.luma_nr = 0.;
    s.masks.push(Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.10, 0.12],
            max: [0.9, 0.92],
            feather: 0.25,
        })],
        adjustments: LocalAdjustments {
            noise: 100.,
            ..Default::default()
        },
        opacity: 0.8,
        invert: false,
    });
    verify(&s);
    s.edge_demosaic = false;
    assert_eq!(viewport::params(&raw, &s, window).unwrap(), params);
    raw.metadata.cfa_pattern = "RGGB".into();
    raw.metadata.black_levels = vec![0.; 4];
    s.edge_demosaic = true;
    assert_eq!(support(&raw, &s, 1), 7);
}

fn preview_error(native: &RenderedImage, fit: &RenderedImage, ds: usize) -> f64 {
    // Compare in linear light. Use complete interior blocks to avoid
    // mixing the filter response with sensor-edge extrapolation.
    let luma = |im: &RenderedImage, x: usize, y: usize| {
        let i = 4 * (y * im.width + x);
        let v = |c: usize| color::srgb_linearize(f32::from(im.rgba[i + c]) / 255.);
        (v(0) + 2. * v(1) + v(2)) * 0.25
    };
    let mut error = 0.;
    for y in 1..fit.height - 1 {
        for x in 1..fit.width - 1 {
            let mut sum = 0.;
            for dy in 0..ds {
                for dx in 0..ds {
                    sum += luma(native, x * ds + dx, y * ds + dy);
                }
            }
            error += f64::from(sum / (ds * ds) as f32 - luma(fit, x, y)).powi(2);
        }
    }
    error
}

#[test]
fn xtrans_fit_tracks_native_luminance_without_changing_the_export() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let mut old = settings();
    old.mark_luma_nr_edit();
    old.match_xtrans_preview = false;
    old.color_nr = 25.;
    for amount in [35., 100.] {
        old.luma_nr = amount;
        let mut current = old.clone();
        current.mark_luma_nr_edit();
        let full = |s: &DevelopSettings| cpu.render(&raw, s, &RenderParams::full()).unwrap().image;
        let native = full(&current);
        assert!(native == full(&old));
        for ds in [2, 4, 8] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu
                .working_image_for_settings(&raw, &p, &current, None)
                .unwrap();
            let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            let saved = render(&old);
            let preview = render(&current);
            let before = preview_error(&native, &saved, ds);
            let after = preview_error(&native, &preview, ds);
            if ds < 8 {
                assert!(after < before, "L{amount} 1/{ds}: {before} -> {after}");
            } else {
                assert!(after <= before, "L{amount} 1/{ds}: {before} -> {after}");
            }
            assert!(saved == render(&old));
        }
    }
}

#[test]
fn xtrans_fit_uses_the_same_luminance_for_local_noise_and_the_global_sliders() {
    let cpu = CpuRenderer::default();
    for raw in [chart(), bayer_chart()] {
        for edge in [false, true] {
            let mut s = settings();
            s.edge_demosaic = edge;
            s.color_nr = 35.;
            s.luma_nr = 35.;
            let p = RenderParams {
                downsample: 4,
                region: None,
            };
            let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
            let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            let old = render(&s);
            s.mark_luma_nr_edit();
            let expected = render(&s);
            assert_eq!(expected != old, edge && raw.metadata.cfa_dims() == (6, 6));
            let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                min: [0.; 2],
                max: [1.; 2],
                feather: 0.,
            });
            mask.adjustments.noise = 35.;
            s.masks = vec![mask];
            s.color_nr = 0.;
            s.luma_nr = 0.;
            assert!(render(&s) == expected);
        }
    }
}

#[test]
fn non_multiple_of_four_crop_matches_full_export_with_edge_aware_color() {
    let (w, h) = (96usize, 80usize);
    let mut raw = synth_raw(w, h, 4095, [1.9, 1.0, 1.5, 1.0], None, |x, y| {
        let bright = (x as i32 - 48).pow(2) + (y as i32 - 40).pow(2) <= 18 * 18;
        let ch = (y % 2) * 2 + (x % 2);
        if bright {
            match ch {
                0 => 2200,
                3 => 320,
                _ => 1500,
            }
        } else {
            260 + (((x * 37 + y * 53) % 70) as u16)
        }
    });
    raw.metadata.black_levels = vec![200.0; 4];
    raw.metadata.iso = Some(6400);

    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    edit.color_nr = 25.0;
    edit.luma_nr = 35.0;
    edit.vibrance = 60.0;

    let cpu = CpuRenderer::default();
    let full = cpu.render(&raw, &edit, &RenderParams::full()).unwrap();
    let (rx, ry, rw, rh) = (13usize, 19usize, 45usize, 37usize);
    let crop = cpu
        .render(
            &raw,
            &edit,
            &RenderParams {
                downsample: 1,
                region: Some((rx, ry, rw, rh)),
            },
        )
        .unwrap();
    for y in 0..rh {
        for x in 0..rw {
            let fi = ((ry + y) * w + (rx + x)) * 4;
            let ci = (y * rw + x) * 4;
            assert_eq!(
                &crop.image.rgba[ci..ci + 4],
                &full.image.rgba[fi..fi + 4],
                "crop/full mismatch at ({x},{y})"
            );
        }
    }
}
