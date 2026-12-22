use super::{camera, camera_renderer, chart, profile, table, RenderParams, Renderer, BLOCK};
use rpe_core::{
    color::{mat3_mul, WorkingSpace},
    dcp::{CameraProfile, Encoding, HsvTable},
    DevelopSettings,
};

fn saturated() -> CameraProfile {
    let mut p = profile();
    p.primary.forward_matrix = Some([
        [0.72, 0.18, 0.0643],
        [0.16, 0.81, 0.03],
        [0.01, 0.01, 0.8051],
    ]);
    p
}

fn codes(x: [f32; 3]) -> [u8; 3] {
    x.map(|v| (255. * v).round() as u8)
}

fn almost_equal(x: [u8; 3], y: [u8; 3]) {
    for (a, b) in x.into_iter().zip(y) {
        assert!(a.abs_diff(b) <= 1, "{x:?} vs {y:?}");
    }
}

#[test]
fn missing_and_neutral_maps_agree_across_saturated_colors() {
    let mut p = saturated();
    let mut q = p.primary.clone();
    q.illuminant = 21;
    p.secondary = Some(q);
    let mut input = camera([1.; 3]);
    for curve in [false, true] {
        p.tone_curve = curve.then(|| vec![[0., 0.], [0.5, 0.65], [1., 1.]]);
        for ev in [-1., 0., 1.] {
            input.baseline_exposure = Some(ev);
            let plain = p.transform(&input).unwrap();
            assert!(plain.linear_prophoto([0.75, 0.01, 0.01])[1] < -0.10);
            assert!((0.01..0.99).contains(&plain.prepared.secondary_weight));
            for encoding in [Encoding::Linear, Encoding::Srgb] {
                let mut mapped = p.clone();
                let neutral = HsvTable {
                    dimensions: [1, 2, 2],
                    encoding,
                    cells: vec![[0., 1., 1.]; 4],
                };
                mapped.primary.hue_sat_map = Some(neutral.clone());
                for shift in [0., 0.0001] {
                    let mut other = neutral.clone();
                    other.cells[1][0] = shift;
                    mapped.secondary.as_mut().unwrap().hue_sat_map = Some(other);
                    let t = mapped.transform(&input).unwrap();
                    for sample in [
                        [0.75, 0.01, 0.01],
                        [0.4, 0.02, 0.2],
                        [0.75, 0.01, 0.4],
                        [0.2; 3],
                        [1.4, 0.5, 0.3],
                    ] {
                        almost_equal(
                            codes(t.render_srgb(sample)),
                            codes(plain.render_srgb(sample)),
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn saturated_blue_and_magenta_keep_headroom_with_no_correction() {
    let mut p = profile();
    p.primary.forward_matrix = Some(mat3_mul(
        &WorkingSpace::LinearProPhoto.to_xyz_matrix(),
        &[
            [1.22, -0.18, -0.04],
            [-0.10, 1.24, -0.14],
            [-0.08, -0.04, 1.12],
        ],
    ));
    for map in [None, Some(table(0.)), Some(table(0.0001))] {
        p.primary.hue_sat_map = map;
        let t = p.transform(&camera([1.; 3])).unwrap();
        let blue = codes(t.render_srgb([0.1, 0.02, 0.95]));
        assert!(blue[2] > 130 && blue[0] == 0);
        let pink = codes(t.render_srgb([1., 0.01, 0.5]));
        assert!(pink[0] > pink[2] && pink[2] > pink[1] && pink[1] > 70);
        assert_ne!(pink, codes(t.render_srgb([1.5, 0.015, 0.75])));
    }
}

#[test]
fn signed_noise_remains_smooth_through_both_shadow_transitions() {
    let mut p = profile();
    let input = camera([1.; 3]);
    let space = WorkingSpace::LinearProPhoto;
    for shift in [None, Some(0.), Some(0.0001), Some(2.)] {
        p.primary.hue_sat_map = shift.map(table);
        let t = p.transform(&input).unwrap();
        let sample = [0.01, -0.001, 0.004];
        if shift == Some(2.) {
            let corrected = t.prepared.apply_hue_sat(t.linear_prophoto(sample));
            assert_eq!(
                codes(t.render_srgb(sample)),
                codes(space.encode_srgb(corrected))
            );
        } else {
            almost_equal(
                codes(t.render_srgb(sample)),
                codes(space.encode_srgb(t.linear_prophoto(sample))),
            );
        }
        for vary_peak in [false, true] {
            let mut previous = None;
            for n in 0..=1000 {
                let x = n as f32 / 1000.;
                let sample = if vary_peak {
                    [x * 0.1, -0.01, x * 0.04]
                } else {
                    [0.015, 0.001 - 0.003 * x, 0.006]
                };
                let code = codes(t.render_srgb(sample));
                if let Some(old) = previous {
                    for (a, b) in code.into_iter().zip(old) {
                        assert!(a.abs_diff(b) <= 2, "{shift:?} {n} {old:?} -> {code:?}");
                    }
                }
                previous = Some(code);
            }
        }
    }
}

#[test]
fn only_new_profile_selections_align_the_floor_in_preview_and_export() {
    let mut raw = chart();
    for (y, row) in raw.samples.chunks_exact_mut(raw.width).enumerate() {
        for (x, v) in row.iter_mut().enumerate() {
            *v = ([0.75, 0.01, 0.01][x % 2 + y % 2] * 16383_f32).round() as u16;
        }
    }
    let render = |map, current, tone, exposure| {
        let mut p = saturated();
        p.primary.hue_sat_map = map;
        let (cpu, mut edit) = camera_renderer(&raw, p);
        edit.exposure = exposure;
        edit.dcp_camera_tone = tone;
        edit.dcp_camera_boundary = current;
        let saved = DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap();
        let full = cpu
            .render(&raw, &saved, &RenderParams::full())
            .unwrap()
            .image;
        let sample = |pixels: &[u8], width: usize| -> [u8; 3] {
            let k = (width * 8 + 8) * 4;
            pixels[k..k + 3].try_into().unwrap()
        };
        let expected = sample(&full.rgba, full.width);
        for params in [
            RenderParams::for_region(BLOCK, BLOCK, 32, 32),
            RenderParams {
                downsample: 2,
                region: None,
            },
        ] {
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let img = cpu.render_working(&head, &raw, &edit, None).unwrap();
            assert_eq!(sample(&img.rgba, img.width), expected);
        }
        expected
    };
    assert_eq!(render(None, false, false, 0.), [189, 0, 85]);
    assert_eq!(render(Some(table(0.)), false, false, 0.), [237, 0, 87]);
    for tone in [false, true] {
        for exposure in [-1., 0., 1.] {
            let expected = render(Some(table(0.)), false, tone, exposure);
            almost_equal(render(None, true, tone, exposure), expected);
            almost_equal(render(Some(table(0.0001)), true, tone, exposure), expected);
        }
    }
}

#[test]
fn small_table_changes_do_not_switch_shadow_handling_abruptly() {
    let mut p = profile();
    let input = camera([1.; 3]);
    let sample = [0.017, -0.002, 0.006];
    let mut prev = codes(p.transform(&input).unwrap().render_srgb(sample));
    for i in 0..=700 {
        p.primary.hue_sat_map = Some(table(i as f32 * 0.001));
        let current = codes(p.transform(&input).unwrap().render_srgb(sample));
        almost_equal(prev, current);
        prev = current;
    }
}
