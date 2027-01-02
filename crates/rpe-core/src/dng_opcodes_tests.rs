use super::*;
use crate::{color, CpuRenderer, DecodedRaw, DevelopSettings, RenderParams, Renderer};

fn encode_vignette(k: [f64; 5], center: [f64; 2]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&1u32.to_be_bytes()); // count
    out.extend_from_slice(&OP_FIX_VIGNETTE_RADIAL.to_be_bytes());
    out.extend_from_slice(&0x0103_0000u32.to_be_bytes());
    out.extend_from_slice(&1u32.to_be_bytes()); // optional
    out.extend_from_slice(&56u32.to_be_bytes());
    for v in k {
        out.extend_from_slice(&v.to_be_bytes());
    }
    for v in center {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

fn encode_warp(planes: &[WarpPlane], center: [f64; 2], prefix_unknown: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let count = if prefix_unknown { 2u32 } else { 1u32 };
    out.extend_from_slice(&count.to_be_bytes());
    if prefix_unknown {
        out.extend_from_slice(&9u32.to_be_bytes()); // GainMap (skipped)
        out.extend_from_slice(&0x0104_0000u32.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&12u32.to_be_bytes());
        out.extend_from_slice(&[0u8; 12]);
    }
    let payload_len = (4 + (6 * planes.len() + 2) * 8) as u32;
    out.extend_from_slice(&OP_WARP_RECTILINEAR.to_be_bytes());
    out.extend_from_slice(&0x0103_0000u32.to_be_bytes());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&payload_len.to_be_bytes());
    out.extend_from_slice(&(planes.len() as u32).to_be_bytes());
    for p in planes {
        for v in p.kr {
            out.extend_from_slice(&v.to_be_bytes());
        }
        for v in p.kt {
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    for v in center {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

#[test]
fn parses_valid_vignette_and_warp_and_skips_unknown_opcodes() {
    let vbytes = encode_vignette([0.4, -0.1, 0.05, 0.0, 0.0], [0.5, 0.5]);
    let v = parse_opcode_list2(&vbytes).unwrap();
    assert_eq!(v.center, [0.5, 0.5]);
    assert!((v.k[0] - 0.4).abs() < 1e-12);

    let p1 = WarpPlane {
        kr: [0.99, 0.015, -0.002, 0.001],
        kt: [0.0, 0.0],
    };
    let w1 = parse_opcode_list3(&encode_warp(&[p1], [0.5, 0.5], true)).unwrap();
    assert_eq!(w1.planes, [p1, p1, p1]);

    let p_r = WarpPlane {
        kr: [0.992, 0.010, 0.0, 0.0],
        kt: [0.0, 0.0],
    };
    let p_g = WarpPlane {
        kr: [0.990, 0.008, 0.0, 0.0],
        kt: [0.0, 0.0],
    };
    let p_b = WarpPlane {
        kr: [0.989, 0.009, 0.0, 0.0],
        kt: [0.0, 0.0],
    };
    let w3 = parse_opcode_list3(&encode_warp(&[p_r, p_g, p_b], [0.51, 0.49], false)).unwrap();
    assert_eq!(w3.planes, [p_r, p_g, p_b]);
    assert_eq!(w3.center, [0.51, 0.49]);
}

#[test]
fn rejects_truncated_nonfinite_out_of_range_and_folding_opcodes() {
    assert!(parse_opcode_list2(&[]).is_none());
    assert!(parse_opcode_list3(&[0, 0, 0, 1, 0]).is_none());

    // Negative / inverting vignette gain rejected.
    let bad_v = encode_vignette([-2.0, 0.0, 0.0, 0.0, 0.0], [0.5, 0.5]);
    assert!(parse_opcode_list2(&bad_v).is_none());
    let nan_v = encode_vignette([f64::NAN, 0.0, 0.0, 0.0, 0.0], [0.5, 0.5]);
    assert!(parse_opcode_list2(&nan_v).is_none());

    // Folding warp polynomial rejected.
    let fold = WarpPlane {
        kr: [0.9, -0.4, 0.0, 0.0],
        kt: [0.0, 0.0],
    };
    assert!(parse_opcode_list3(&encode_warp(&[fold], [0.5, 0.5], false)).is_none());
    // Out-of-bounds optical center rejected.
    let ok = WarpPlane {
        kr: [0.99, 0.01, 0.0, 0.0],
        kt: [0.0, 0.0],
    };
    assert!(parse_opcode_list3(&encode_warp(&[ok], [0.05, 0.5], false)).is_none());
}

fn synthetic_dng_raw(w: usize, h: usize, opcodes: Option<DngLensOpcodes>) -> DecodedRaw {
    let mut samples = vec![0u16; w * h];
    for y in 0..h {
        for x in 0..w {
            // Sharp vertical edge at x = w * 3 / 4 with a 1px lateral CA offset
            // on the Red channel so 3-plane WarpRectilinear can realign it.
            let is_r = (y % 2 == 0) && (x % 2 == 0);
            let edge = if is_r { w * 3 / 4 + 2 } else { w * 3 / 4 };
            let v = if x >= edge { 32000u16 } else { 8000u16 };
            samples[y * w + x] = v;
        }
    }
    let metadata = serde_json::from_value(serde_json::json!({
        "make": "Synthetic",
        "model": "LensDNG",
        "orientation": "Normal",
        "width": w,
        "height": h,
        "cfa_pattern": "RGGB",
        "bits_per_sample": 16,
        "white_level": 65535,
        "black_levels": [0.0, 0.0, 0.0, 0.0],
        "wb_coeffs": [1.0, 1.0, 1.0, 1.0],
        "color_matrix": color::invert3(&color::SRGB_TO_XYZ_D65).unwrap(),
        "active_area": [0, 0, w, h],
        "crop_area": [8, 8, w - 16, h - 16]
    }))
    .unwrap();
    let mut raw = DecodedRaw {
        metadata,
        width: w,
        height: h,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    };
    raw.as_shot_estimate.lens_opcodes = opcodes;
    raw
}

#[test]
fn dng_lens_opcodes_brighten_corners_realign_ca_match_regions_and_preserve_v1() {
    let (w, h) = (192usize, 144usize);
    let opcodes = DngLensOpcodes {
        active_area: [0, 0, w as u32, h as u32],
        vignette: Some(FixVignetteRadial {
            k: [0.5, 0.0, 0.0, 0.0, 0.0],
            center: [0.5, 0.5],
        }),
        warp: Some(WarpRectilinear {
            planes: [
                WarpPlane {
                    kr: [1.04, 0.0, 0.0, 0.0],
                    kt: [0.0, 0.0],
                },
                WarpPlane {
                    kr: [0.99, 0.02, 0.0, 0.0],
                    kt: [0.0, 0.0],
                },
                WarpPlane {
                    kr: [0.99, 0.02, 0.0, 0.0],
                    kt: [0.0, 0.0],
                },
            ],
            center: [0.5, 0.5],
        }),
    };
    let raw_with = synthetic_dng_raw(w, h, Some(opcodes));
    let raw_none = synthetic_dng_raw(w, h, None);
    let cpu = CpuRenderer::default();

    // V1 legacy edit ignores DNG lens opcodes bit-for-bit.
    let v1 = DevelopSettings::default();
    assert_eq!(
        cpu.render(&raw_with, &v1, &RenderParams::full())
            .unwrap()
            .image,
        cpu.render(&raw_none, &v1, &RenderParams::full())
            .unwrap()
            .image
    );

    // V2 upgrade enables DNG lens correction: corners brighten from vignette
    // and warp shifts geometry relative to uncorrected render.
    let mut v2 = DevelopSettings::default();
    v2.upgrade_process();
    v2.sharpen.amount = 0.0;
    v2.color_nr = 0.0;
    let full = cpu
        .render(&raw_with, &v2, &RenderParams::full())
        .unwrap()
        .image;
    let mut v2_off = v2.clone();
    v2_off.dng_lens_correction = false;
    let uncorrected = cpu
        .render(&raw_with, &v2_off, &RenderParams::full())
        .unwrap()
        .image;
    assert_ne!(full, uncorrected);
    // Corner pixel is brighter with FixVignetteRadial active.
    assert!(full.rgba[1] > uncorrected.rgba[1] + 5);

    // 1:1 region render matches full-frame export bit-for-bit!
    let (rx, ry, rw, rh) = (32, 24, 96, 64);
    let region = cpu
        .render(&raw_with, &v2, &RenderParams::for_region(rx, ry, rw, rh))
        .unwrap()
        .image;
    for (row_idx, row) in region.rgba.chunks_exact(rw * 4).enumerate() {
        let start = ((ry + row_idx) * full.width + rx) * 4;
        assert_eq!(row, &full.rgba[start..start + rw * 4]);
    }

    // Fit preview (downsample 2) also applies lens correction cleanly.
    let fit_params = RenderParams {
        downsample: 2,
        region: None,
    };
    let fit_on = cpu.render(&raw_with, &v2, &fit_params).unwrap().image;
    let fit_off = cpu.render(&raw_with, &v2_off, &fit_params).unwrap().image;
    assert_ne!(fit_on, fit_off);
    assert!(fit_on.rgba[1] > fit_off.rgba[1] + 5);

    // NativeHeadCache invalidates cleanly when toggling dng_lens_correction,
    // and cancellation stops cleanly mid-vignette / mid-warp.
    let raw_arc = std::sync::Arc::new(raw_with);
    let mut cache = crate::render::viewport::NativeHeadCache::default();
    let p = crate::render::viewport::params(&raw_arc, &v2, (16, 16, 64, 64)).unwrap();
    assert!(cache.prepare(&cpu, &raw_arc, &p, &v2, None).is_some());
    assert!(cache.matches(&cpu, &raw_arc, &p, &v2));
    assert!(!cache.matches(&cpu, &raw_arc, &p, &v2_off));
    assert!(cache.prepare(&cpu, &raw_arc, &p, &v2_off, None).is_some());
    assert!(cache.matches(&cpu, &raw_arc, &p, &v2_off));

    let stop = AtomicBool::new(true);
    let ops = raw_arc.lens_opcodes().unwrap();
    let mut buf = vec![[0.5f32; 3]; 16 * 16];
    assert!(ops
        .apply_vignette(&mut buf, (0, 0, 16), 1, Some(&stop))
        .is_none());
    assert!(ops
        .apply_warp(&buf, (0, 0, 16, 16), (0, 0, 16, 16), 1, Some(&stop))
        .is_none());
}

fn scaled_warp(w: usize, h: usize, scale: f64) -> DngLensOpcodes {
    let plane = WarpPlane {
        kr: [scale, 0.0, 0.0, 0.0],
        kt: [0.0, 0.0],
    };
    DngLensOpcodes {
        active_area: [0, 0, w as u32, h as u32],
        vignette: Some(FixVignetteRadial {
            k: [0.5, 0.0, 0.0, 0.0, 0.0],
            center: [0.5, 0.5],
        }),
        warp: Some(WarpRectilinear {
            planes: [plane; 3],
            center: [0.5, 0.5],
        }),
    }
}

#[test]
fn small_corner_tiles_match_the_whole_photo_when_the_warp_reaches_outside() {
    let (w, h) = (192usize, 144usize);
    let raw = synthetic_dng_raw(w, h, Some(scaled_warp(w, h, 1.3)));
    let cpu = CpuRenderer::default();
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.sharpen.amount = 0.0;
    edit.color_nr = 0.0;
    let full = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
        .unwrap();
    let full_cam = full.camera_rgb();
    for (tw, th) in [(4, 4), (1, 9)] {
        for x in [0, full.width - tw] {
            for y in [0, full.height - th] {
                let tile = RenderParams::for_region(x, y, tw, th);
                let tile = cpu
                    .working_image_for_settings(&raw, &tile, &edit, None)
                    .unwrap();
                for (j, row) in tile.camera_rgb().chunks_exact(tw).enumerate() {
                    let start = (y + j) * full.width + x;
                    assert_eq!(row, &full_cam[start..start + tw], "{tw}x{th} at {x},{y}");
                }
            }
        }
    }
}

#[test]
fn ai_input_lines_up_with_the_edit_it_is_blended_into() {
    let (w, h) = (192usize, 144usize);
    let raw = synthetic_dng_raw(w, h, Some(scaled_warp(w, h, 0.9)));
    let cpu = CpuRenderer::default();
    let full = RenderParams::full();
    let mut v2 = DevelopSettings::default();
    v2.upgrade_process();
    // Same reconstruction on both sides, so only alignment can differ.
    v2.edge_demosaic = false;
    let mut v2_off = v2.clone();
    v2_off.dng_lens_correction = false;
    let v1 = DevelopSettings::default();
    let input = |edit: &DevelopSettings| cpu.ai_input(&raw, &full, edit, None).unwrap();
    for (edit, corrected) in [(&v2, true), (&v2_off, false), (&v1, false)] {
        assert_eq!(raw.corrects_lens(edit), corrected);
        let head = cpu
            .working_image_for_settings(&raw, &full, edit, None)
            .unwrap();
        assert_eq!(input(edit).camera_rgb(), head.camera_rgb());
    }
    assert_ne!(input(&v2).camera_rgb(), input(&v1).camera_rgb());
    assert!(!synthetic_dng_raw(w, h, None).corrects_lens(&v2));
}

#[test]
fn native_ai_plate_matches_desktop_with_lens_opcodes_and_xtrans() {
    use crate::{
        render::{
            camera_dimensions,
            viewport::{AiWindowRender, AiWindowSource, Window},
        },
        AiPlate,
    };
    use std::sync::Arc;
    struct Plate(AiPlate);
    impl AiWindowSource for Plate {
        fn read(&mut self, (x, y, w, h): Window, _: Option<&AtomicBool>) -> crate::Result<AiPlate> {
            let rgb = (y..y + h)
                .flat_map(|j| {
                    self.0.rgb[j * self.0.width + x..j * self.0.width + x + w]
                        .iter()
                        .copied()
                })
                .collect();
            Ok(AiPlate::new(w, h, rgb).unwrap())
        }
    }
    let (w, h) = (264, 192);
    for pattern in ["RGGB", crate::test_support::XTRANS] {
        let mut raw = synthetic_dng_raw(w, h, Some(scaled_warp(w, h, 0.95)));
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.wb_coeffs = [1.7, 1., 1.3, 1.];
        let raw = Arc::new(raw);
        let (w, h) = camera_dimensions(&raw);
        let plate = AiPlate::new(
            w,
            h,
            (0..w * h)
                .map(|i| [4000 + (i % 1000) as u16, 5000 + (i % 719) as u16, 6000])
                .collect(),
        )
        .unwrap();
        let cpu = CpuRenderer::default();
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        crate::develop::set_ai_denoise(&mut settings, true);
        settings.ai_denoise.amount = 52.;
        settings.luma_nr = 30.;
        settings.color_nr = 25.;
        assert!(raw.corrects_lens(&settings));
        let full = cpu
            .render_with_ai_plate(&raw, &settings, &RenderParams::full(), Some(plate.clone()))
            .unwrap()
            .image;
        let mut native = AiWindowRender::new(&cpu, Arc::clone(&raw), settings, Plate(plate), None)
            .unwrap()
            .unwrap();
        for (x, y, tw, th) in [(0, 0, 70, 60), (w - 80, h - 60, 80, 60), (83, 77, 90, 66)] {
            let tile = native
                .render(&cpu, (x, y, tw, th), None, None)
                .unwrap()
                .unwrap();
            for j in 0..th {
                let start = ((y + j) * w + x) * 4;
                assert_eq!(
                    &tile.rgba[j * tw * 4..(j + 1) * tw * 4],
                    &full.rgba[start..start + tw * 4],
                    "{pattern}, tile {x} {y}, row {j}"
                );
            }
        }
    }
}
