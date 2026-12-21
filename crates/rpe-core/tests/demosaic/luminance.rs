//! The DCT sees signed camera luma. Flooring the Color blend before the
//! same correction adds positive speckles to dark samples below black.
use super::*;
use rpe_core::{render::viewport, ProcessVersion, Profile, RenderedImage};
use std::sync::Arc;

fn shadows(pattern: &str) -> DecodedRaw {
    let mut raw = mosaic(pattern, |_, _| [0.; 3]);
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.black_levels.fill(512.);
    raw.metadata.wb_coeffs = [2., 1., 1.75, 1.];
    raw.metadata.iso = Some(12800);
    let mut seed = 42u32;
    for (i, sample) in raw.samples.iter_mut().enumerate() {
        let (x, y) = (i % raw.width, i / raw.width);
        let channel = raw.metadata.cfa_color_at(y, x).plane();
        // A flat just above black and a dark red edge under strong noise.
        let level = if x < LEFT + W * 3 / 4 {
            32.
        } else {
            [240., 40., 15.][channel]
        };
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (seed >> 24) as f32 - 127.5;
        *sample = (512. + level / raw.metadata.wb_coeffs[channel] + noise).round() as u16;
    }
    raw
}

fn edit() -> DevelopSettings {
    let mut s = selected();
    s.sharpen.amount = 0.;
    s.luma_nr = 100.;
    s
}

fn old(s: &DevelopSettings) -> DevelopSettings {
    DevelopSettings {
        signed_luminance: false,
        ..s.clone()
    }
}

fn mean_change(a: &RenderedImage, b: &RenderedImage) -> f32 {
    a.rgba
        .iter()
        .zip(&b.rgba)
        .map(|(&x, &y)| f32::from(x.abs_diff(y)))
        .sum::<f32>()
        / (W * H * 3) as f32
}

fn metrics(image: &RenderedImage) -> (f32, f32, f32) {
    let at = |x: usize, y: usize| {
        let i = 4 * (y * W + x);
        let [r, g, b] = std::array::from_fn(|k| f32::from(image.rgba[i + k]));
        ((r + 2. * g + b) * 0.25, r - g, b - g)
    };
    let (mut hp, mut rg, mut bg, mut edge, mut n) = (0., 0., 0., 0., 0.);
    for y in 16..H - 16 {
        for x in 16..W / 2 {
            let (v, r, b) = at(x, y);
            let nearby = (at(x - 1, y).0 + at(x + 1, y).0 + at(x, y - 1).0 + at(x, y + 1).0) * 0.25;
            hp += (v - nearby).powi(2);
            rg += r;
            bg += b;
            edge += at(W * 3 / 4 + 8 + x % 24, y).1;
            n += 1.;
        }
    }
    ((hp / n).sqrt(), rg.hypot(bg) / n, edge / n)
}

#[test]
fn negative_color_samples_do_not_restore_the_removed_grain() {
    let cpu = CpuRenderer::default();
    let raw = shadows("RGGB");
    let mut s = edit();
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    assert!(head.camera_rgb().iter().any(|v| v.iter().any(|x| *x < 0.)));
    for profile in [Profile::Camera, Profile::Linear] {
        s.set_profile(profile);
        for ev in [0., 2.] {
            s.exposure = ev;
            let render = |e: &DevelopSettings| cpu.render_working(&head, &raw, e, None).unwrap();
            let prior = render(&old(&s));
            let current = render(&s);
            let a = metrics(&prior);
            let b = metrics(&current);
            println!("{profile:?} EV {ev} noise/cast/red edge {a:?} -> {b:?}");
            assert!(b.0 < a.0 * 0.8);
            assert!(b.1 < a.1 + 1.);
            assert!(b.2 > 0.9 * a.2 && b.2 > 3.);
        }
    }
}

#[test]
fn low_amounts_are_continuous_and_zero_preserves_previous_edits() {
    let cpu = CpuRenderer::default();
    let raw = shadows("RGGB");
    let s = edit();
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    let render = |e: &DevelopSettings| cpu.render_working(&head, &raw, e, None).unwrap();
    for (color, luma) in [(25., 0.), (0., 25.), (0., 50.), (0., 100.)] {
        let mut curve = s.clone();
        let mut value = |step: f32| {
            curve.color_nr = if color == 0. { step } else { color };
            curve.luma_nr = if luma == 0. { step } else { luma };
            if step == 0. {
                assert!(render(&curve) == render(&old(&curve)));
            }
            render(&curve)
        };
        let off = value(0.);
        assert!(mean_change(&off, &value(0.001)) < 0.01);
        assert!(mean_change(&off, &value(1.)) < 1.);
    }
    let params = RenderParams {
        downsample: 3,
        region: None,
    };
    let fit = |e: &DevelopSettings| cpu.render(&raw, e, &params).unwrap().image;
    assert!(fit(&s) == fit(&old(&s)));
    let mut prior = old(&s);
    let saved = prior.to_json().unwrap();
    assert!(!saved.contains("signed_luminance"));
    let restored = DevelopSettings::from_json(&saved).unwrap();
    assert!(render(&prior) == render(&restored));
    assert!(render(&prior) != render(&s));
    prior.set_slider("luma_nr", 100.);
    assert!(render(&prior) == render(&s));
    prior.process_version = ProcessVersion::V1;
    assert!(render(&prior) == render(&old(&prior)));
}

#[test]
fn local_and_global_use_the_same_signed_correction_across_windows() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = shadows(pattern);
        let mut s = edit();
        s.color_nr = 100.;
        let global = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
        s.color_nr = 0.;
        s.luma_nr = 0.;
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.noise = 100.;
        s.masks.push(mask);
        let local = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
        assert!(local == global);
        assert!(
            local
                != cpu
                    .render(&raw, &old(&s), &RenderParams::full())
                    .unwrap()
                    .image
        );
        compare_pans(
            &cpu,
            &Arc::new(raw),
            &s,
            &global,
            &mut viewport::NativeHeadCache::default(),
        );
    }
}

fn compare_pans(
    cpu: &CpuRenderer,
    raw: &Arc<DecodedRaw>,
    settings: &DevelopSettings,
    full: &RenderedImage,
    cache: &mut viewport::NativeHeadCache,
) {
    for window in [(0, 0, 80, 60), (43, 15, 122, 98), (W - 80, H - 60, 80, 60)] {
        let params = viewport::params(raw, settings, window).unwrap();
        let head = cache.prepare(cpu, raw, &params, settings, None).unwrap();
        let stop = AtomicBool::new(true);
        let render =
            |cancel| viewport::render_checked(cpu, head, raw, settings, window, cancel).unwrap();
        assert!(render(Some(&stop)).is_none());
        let region = render(None).unwrap();
        assert_eq!((region.width, region.height), (window.2, window.3));
        for (j, row) in region.rgba.chunks_exact(window.2 * 4).enumerate() {
            let i = ((j + window.1) * W + window.0) * 4;
            assert_eq!(row, &full.rgba[i..i + row.len()]);
        }
    }
}

#[test]
fn signed_luminance_matches_full_frame_on_pans_and_bypasses_both_filters_for_ai() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = Arc::new(shadows(pattern));
        let mut cache = viewport::NativeHeadCache::default();
        let mut s = edit();
        s.color_nr = 25.;
        s.luma_nr = 100.;
        assert!(s.signed_luminance);
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.15, 0.2],
            max: [0.85, 0.9],
            feather: 0.1,
        });
        mask.adjustments.noise = 65.;
        for edge in [false, true] {
            s.set_edge_demosaic(edge);
            s.masks.clear();
            let global = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
            compare_pans(&cpu, &raw, &s, &global, &mut cache);
            s.masks.push(mask.clone());
            let masked = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
            assert!(global != masked);
            compare_pans(&cpu, &raw, &s, &masked, &mut cache);
        }
        // Active AI always uses the full-frame plate, even after a native pan.
        s.ai_denoise.enabled = true;
        s.ai_denoise.amount = 50.;
        assert!(viewport::params(&raw, &s, (43, 15, 122, 98)).is_none());
        let ai = |e: &DevelopSettings| {
            cpu.render_with_ai_plate(
                &raw,
                e,
                &RenderParams::full(),
                Some(AiPlate::new(W, H, vec![[2200, 2000, 2100]; W * H]).unwrap()),
            )
            .unwrap()
            .image
        };
        let applied = ai(&s);
        assert!(applied == ai(&old(&s)));
        s.color_nr = 0.;
        s.luma_nr = 0.;
        s.masks.clear();
        assert!(applied == ai(&s));
    }
}
