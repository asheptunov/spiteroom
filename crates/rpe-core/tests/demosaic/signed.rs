use super::*;
use rpe_core::{Profile, RenderedImage};

fn flat(pattern: &str, level: i32, noise: [i32; 3]) -> DecodedRaw {
    let mut raw = mosaic(pattern, |_, _| [0.; 3]);
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    let period = if pattern.len() == 4 { 2 } else { 6 };
    let mut seed = 101_u32;
    for (i, sample) in raw.samples.iter_mut().enumerate() {
        let phase = (i / raw.width % period) * period + (i % raw.width % period);
        let channel = match pattern.as_bytes()[phase] {
            b'R' => 0,
            b'G' => 1,
            _ => 2,
        };
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let residual = if seed >> 31 == 0 { -1 } else { 1 };
        *sample =
            (raw.metadata.black_levels[phase] as i32 + level + residual * noise[channel]) as u16;
    }
    raw
}

fn manual(edge: bool) -> DevelopSettings {
    let mut s = selected();
    s.edge_demosaic = edge;
    s.exposure = 3.;
    s.profile = Profile::Linear;
    s.sharpen.amount = 0.;
    s.color_nr = 25.;
    s
}

fn cast(image: &RenderedImage) -> f32 {
    let mut sum = [0.; 3];
    let mut n = 0.;
    for y in 32..H - 32 {
        for x in 32..W - 32 {
            let i = 4 * (y * W + x);
            for (s, p) in sum.iter_mut().zip(&image.rgba[i..i + 3]) {
                *s += *p as f32;
            }
            n += 1.;
        }
    }
    let [r, g, b] = sum;
    (r.max(g).max(b) - r.min(g).min(b)) / n
}

#[test]
fn native_color_guide_averages_both_halves_of_read_noise_and_invalidates_stale_heads() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS, XTRANS_SHIFTED] {
        for noise in [[24, 4, 8], [8, 4, 24]] {
            // Each channel is centered four codes above sensor black. Clipping
            // each site separately would make the noisiest channel brightest.
            let raw = flat(pattern, 4, noise);
            for edge in [false, true] {
                let edit = manual(edge);
                let old = DevelopSettings {
                    signed_color_guide: false,
                    ..edit.clone()
                };
                let head = |s| {
                    cpu.working_image_for_settings(&raw, &RenderParams::full(), s, None)
                        .unwrap()
                };
                let (prior, current) = (head(&old), head(&edit));
                assert_eq!(prior.camera_rgb(), current.camera_rgb());
                assert!(!prior.matches_demosaic(&raw, &edit));
                assert!(!current.matches_demosaic(&raw, &old));
                let render = |h, s| cpu.render_working(h, &raw, s, None).unwrap();
                let before = render(&prior, &old);
                let after = render(&current, &edit);
                let (a, b) = (cast(&before), cast(&after));
                println!("{pattern} edge={edge} noise={noise:?} cast {a:.2} -> {b:.2}");
                assert!(b < a * 0.5, "{pattern} edge={edge}: {a} -> {b}");
                assert_eq!(render(&prior, &edit), after);
                assert_eq!(render(&current, &old), before);
                let params = RenderParams {
                    downsample: 4,
                    region: None,
                };
                let fit = cpu
                    .working_image_for_settings(&raw, &params, &old, None)
                    .unwrap();
                assert!(fit.matches_demosaic(&raw, &edit));
                assert_eq!(render(&fit, &edit), render(&fit, &old));
            }
        }
    }
}

#[test]
fn native_color_excludes_masked_sensor_margins_for_local_and_global_noise() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let mut raw = flat(pattern, 32, [0; 3]);
        let (w, h) = (W - 3, H - 3);
        raw.metadata.crop_area = Some([LEFT as u32, TOP as u32, w as u32, h as u32]);
        let mut other = raw.clone();
        let period = raw.metadata.cfa_dims().0;
        for (i, sample) in other.samples.iter_mut().enumerate() {
            if i % raw.width >= LEFT + w || i / raw.width >= TOP + h {
                let phase = (i / raw.width % period) * period + i % raw.width % period;
                *sample = if pattern.as_bytes()[phase] == b'R' {
                    170
                } else {
                    0
                };
            }
        }
        for (edge, local) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut edit = manual(edge);
            if local {
                edit.color_nr = 0.;
                let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                    min: [0.; 2],
                    max: [1.; 2],
                    feather: 0.,
                });
                mask.adjustments.noise = 55.;
                edit.masks.push(mask);
            }
            let full = |raw| cpu.render(raw, &edit, &RenderParams::full()).unwrap().image;
            let clean = full(&raw);
            let expected = full(&other);
            // Standard reconstruction itself reads up to three neighbors
            // outside the crop. Local Noise also uses seven pixels of luma
            // support. A contaminated Color guide would reach much farther.
            let border = if edge {
                0
            } else if local {
                10
            } else {
                3
            };
            for y in 0..h - border {
                let row = y * w * 4..(y * w + w - border) * 4;
                assert_eq!(&clean.rgba[row.clone()], &expected.rgba[row]);
            }
            let params = RenderParams::for_region(w - 19, h - 11, 19, 11);
            let patch = cpu.render(&other, &edit, &params).unwrap().image;
            for (row, pixels) in patch.rgba.chunks_exact(19 * 4).enumerate() {
                let end = ((h - 11 + row) * w + w) * 4;
                assert_eq!(pixels, &expected.rgba[end - 19 * 4..end]);
            }
        }
    }
}

#[test]
fn black_is_a_reference_level_not_the_edge_of_the_mosaic() {
    for pattern in PATTERNS {
        let raw = mosaic(pattern, |_, _| [-0.001, -0.00075, -0.0005]);
        let cpu = CpuRenderer::default();
        for params in [
            RenderParams::full(),
            RenderParams::for_region(W - 1, H - 1, 1, 1),
            RenderParams {
                downsample: 6,
                region: None,
            },
        ] {
            let signed = cpu
                .working_image_for_settings(&raw, &params, &selected(), None)
                .unwrap();
            for pixel in signed.camera_rgb() {
                for (v, expected) in pixel.iter().zip([-0.001, -0.00075, -0.0005]) {
                    assert!((v - expected).abs() < 0.00015, "{pattern} {pixel:?}");
                }
            }
            let old = cpu.working_image(&raw, &params, None).unwrap();
            assert!(old.camera_rgb().iter().flatten().all(|&v| v == 0.));
        }
    }
}

#[test]
fn read_noise_cancels_before_reducing_lifted_shadows() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS, XTRANS_SHIFTED] {
        let mut seed = 101u32;
        let mut raw = mosaic(pattern, |_, _| [0.; 3]);
        for y in TOP..TOP + H {
            let period = if pattern.len() == 4 { 2 } else { 6 };
            for x in LEFT..LEFT + W {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let code = raw.metadata.black_levels[(y % period) * period + x % period] as u16;
                raw.samples[y * raw.width + x] = if seed >> 31 == 0 {
                    code - 16
                } else {
                    code + 16
                };
            }
        }
        let params = RenderParams {
            downsample: 6,
            region: None,
        };
        let average = |head: &WorkingImage| {
            let samples = head.camera_rgb();
            samples.iter().flatten().sum::<f32>() / (samples.len() * 3) as f32
        };
        let old = cpu.working_image(&raw, &params, None).unwrap();
        let signed = cpu
            .working_image_for_settings(&raw, &params, &selected(), None)
            .unwrap();
        assert!(average(&old) > 0.0004);
        assert!(
            average(&signed).abs() < 0.00015,
            "{pattern} mean {}",
            average(&signed)
        );
        let full = trial(&raw, RenderParams::full());
        let crop = trial(&raw, RenderParams::for_region(5, 31, 39, 33));
        for (y, row) in crop.camera_rgb().chunks_exact(39).enumerate() {
            let i = (31 + y) * W + 5;
            assert_eq!(row, &full.camera_rgb()[i..i + 39]);
        }
        let mut edit = selected();
        edit.exposure = 3.;
        edit.adaptive_tone = true;
        edit.shadows = 100.;
        edit.luma_nr = 60.;
        edit.color_nr = 50.;
        let image = cpu.render(&raw, &edit, &params).unwrap().image;
        assert_eq!(
            image.rgba,
            cpu.render_working(&signed, &raw, &edit, None).unwrap().rgba
        );
    }
}
