use super::*;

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
