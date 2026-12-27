//! Separate one-code Color jumps from highlight reconstruction (#550).
use super::super::{
    ai_camera_pixel, color, denoised_camera_pixel, tests::synth_raw, CpuRenderer, DecodedRaw,
    DevelopSettings, DisplayPipeline, ManualNr, RenderParams,
};
use super::Mapping;
use crate::test_support::plain_v2;
use crate::{test_support::XTRANS, AiPlate, Mask, MaskGeometry, Renderer};

const AMOUNTS: [f32; 9] = [0., 20., 24.999, 25., 25.001, 26., 29.5, 33., 60.];

fn chart(pattern: &str, white: u32, green: u32) -> DecodedRaw {
    let period = if pattern == XTRANS { 6 } else { 2 };
    let g = green as f32 / white as f32;
    let outer = [0.9, g, if pattern == XTRANS { 0.113 } else { g * 0.5 }];
    let mut raw = synth_raw(144, 144, white, [1.; 4], None, |x, y| {
        let rgb = if (54..90).contains(&x) && (54..90).contains(&y) {
            [1., 0.8, 0.4]
        } else {
            outer
        };
        let plane = match pattern.as_bytes()[(y % period) * period + x % period] {
            b'R' => 0,
            b'G' => 1,
            _ => 2,
        };
        (rgb[plane] * white as f32).round() as u16
    });
    raw.metadata.iso = Some(100);
    raw.metadata.cfa_pattern = pattern.into();
    raw.metadata.black_levels = vec![0.; pattern.len()];
    let opponent = [[1.9, -0.7, -0.2], [-0.4, 1.5, -0.1], [-0.1, -0.35, 1.45]];
    raw.metadata.color_matrix = color::mat3_mul(
        &color::invert3(&opponent).unwrap(),
        &color::invert3(&color::SRGB_TO_XYZ_D65).unwrap(),
    );
    raw
}

fn green_response(raw: &DecodedRaw, smooth: bool, balanced: bool) -> [u8; AMOUNTS.len()] {
    let (x, y) = if raw.metadata.cfa_pattern == XTRANS {
        (88, 92)
    } else {
        (90, 89)
    };
    let cpu = CpuRenderer::default();
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    edit.set_adaptive_tone(true);
    edit.highlights = -75.;
    edit.sharpen.amount = 0.;
    edit.smooth_edge_support = smooth;
    edit.balance_xtrans_guide = balanced;
    let head = cpu
        .working_image_for_settings(raw, &RenderParams::full(), &edit, None)
        .unwrap();
    let pipeline = DisplayPipeline::new(raw, &edit, &cpu).unwrap();
    let mut scene = Mapping::prepare(&head, raw, &edit, None, None, None)
        .unwrap()
        .unwrap();
    // Keep the actual tone and shoulder. Only remove the saturated-channel donors.
    scene.reconstruction = None;
    AMOUNTS.map(|amount| {
        edit.color_nr = amount;
        let pass = ManualNr::prepare(&head, raw, &edit, &cpu.calibration, None, None).unwrap();
        let camera = match &pass {
            Some(p) => denoised_camera_pixel(&head, p, x, y),
            None => ai_camera_pixel(&head, &edit, x, y),
        };
        let display = pipeline.apply(x, y, camera, Some(&scene), None);
        (display[1] * 255.).round() as u8
    })
}

#[test]
fn adjacent_sensor_values_do_not_switch_either_edge_estimate() {
    for (pattern, white, edge) in [
        (XTRANS, 1023, 230),
        (XTRANS, 4095, 924),
        (XTRANS, 16383, 3698),
        (XTRANS, 65535, 14791),
        ("RGGB", 1023, 311),
    ] {
        // Reproduce the original jump with both of its saved settings.
        let read = |green, smooth, balanced| {
            green_response(&chart(pattern, white, green), smooth, balanced)
        };
        let [before, after] = [edge - 1, edge].map(|n| read(n, false, false));
        assert!(before[3].abs_diff(after[3]) > 25);
        for balanced in [false, true] {
            let mut last = read(edge - 2, true, balanced);
            for n in edge - 1..=edge + 1 {
                let current = read(n, true, balanced);
                if n == edge {
                    assert_eq!(after[0], current[0]);
                }
                for (i, amount) in AMOUNTS.iter().enumerate() {
                    assert!(
                    last[i].abs_diff(current[i]) <= 4,
                    "{pattern} balanced={balanced} white={white} at {n}, Color={amount}: {last:?} -> {current:?}"
                );
                }
                assert!(current[2].abs_diff(current[4]) <= 1);
                last = current;
            }
        }
    }
}

#[test]
fn native_undo_reuses_the_head_but_not_the_wrong_edge_blend() {
    let cpu = CpuRenderer::default();
    let full = RenderParams::full();
    for (pattern, edge) in [(XTRANS, 230), ("RGGB", 311)] {
        let raw = chart(pattern, 1023, edge);
        let mut edit = DevelopSettings::default();
        plain_v2(&mut edit);
        edit.set_adaptive_tone(true);
        edit.highlights = -75.;
        let head = cpu
            .working_image_for_settings(&raw, &full, &edit, None)
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let old = |s: &DevelopSettings| DevelopSettings {
            smooth_edge_support: false,
            ..s.clone()
        };
        let original = cpu.render(&raw, &old(&edit), &full).unwrap().image;
        let current = cpu.render(&raw, &edit, &full).unwrap().image;
        assert!(original != current);
        assert!(render(&edit) == current);
        assert!(render(&old(&edit)) == original);
        let crop = cpu
            .render(&raw, &edit, &RenderParams::for_region(81, 80, 25, 24))
            .unwrap()
            .image;
        for (row, pixels) in crop.rgba.chunks_exact(25 * 4).enumerate() {
            let start = 4 * (144 * (row + 80) + 81);
            assert_eq!(pixels, &current.rgba[start..start + pixels.len()]);
        }
        edit.color_nr = 0.;
        assert!(render(&edit) == render(&old(&edit)));
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.noise = 25.;
        edit.masks.push(mask);
        let global = DevelopSettings {
            color_nr: 25.,
            luma_nr: 25.,
            masks: vec![],
            ..edit.clone()
        };
        assert!(render(&edit) == render(&global));
        assert!(render(&old(&edit)) == render(&old(&global)));
        edit.ai_denoise.enabled = true;
        let ai = |s: &DevelopSettings| {
            cpu.render_with_ai_plate(
                &raw,
                s,
                &full,
                Some(AiPlate::new(144, 144, vec![[200, 400, 300]; 144 * 144]).unwrap()),
            )
            .unwrap()
            .image
        };
        assert!(ai(&edit) == ai(&old(&edit)));
    }
}
