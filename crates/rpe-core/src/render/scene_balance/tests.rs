use super::super::tests::{synth_raw, XTRANS};
use super::super::{CpuRenderer, DevelopSettings, RenderParams, Renderer};
use super::*;
use crate::{LocalAdjustments, Mask, MaskComponent, MaskGeometry, ProcessVersion, V2Minor};

fn edits(highlights: f32, shadows: f32) -> DevelopSettings {
    let mut edits = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: V2Minor::V2_2,
        color_nr: 0.,
        highlights,
        shadows,
        ..Default::default()
    };
    edits.set_adaptive_tone(true);
    edits.sharpen.amount = 0.;
    edits
}

/// A bright and a dark half with fine texture in both.
fn photo() -> DecodedRaw {
    synth_raw(264, 180, 4096, [2., 1., 1.5, 1.], None, |x, y| {
        let base = if x < 132 { 40 } else { 1200 };
        base + base * ((x / 2 * 7 + y / 2 * 13) % 11) as u16 / 20
    })
}

fn model(raw: &DecodedRaw) -> Model {
    let head = CpuRenderer::default()
        .working_image(raw, &RenderParams::full(), None)
        .unwrap();
    Model::measure(&head, raw, [2., 1., 1.5], None).unwrap()
}

const DARK: [f32; 2] = [0.2, 0.5];
const BRIGHT: [f32; 2] = [0.8, 0.5];

#[test]
fn each_slider_moves_its_own_side_of_the_pivot() {
    let m = model(&photo());
    let t = m.tones;
    assert!(t.low < t.pivot && t.pivot < t.high);
    let (dark, bright) = (t.pivot - 2., t.pivot + 2.);
    for sign in [-1., 1.] {
        let shadows = [0., sign];
        let highlights = [sign, 0.];
        assert!(sign * m.change(DARK, dark, shadows) > 0.3);
        assert!(sign * m.change(BRIGHT, bright, highlights) > 0.3);
        assert!(m.change(DARK, dark, highlights).abs() < 0.15);
        assert!(m.change(BRIGHT, bright, shadows).abs() < 0.15);
    }
    // Half of the slider gives half of the stops.
    let [half, full] = [0.5, 1.].map(|v| m.change(BRIGHT, bright, [-v, 0.]));
    assert!((half * 2. - full).abs() < 1e-5);
}

#[test]
fn brightness_order_and_texture_survive_every_setting() {
    let m = model(&photo());
    for highlights in [-1., 0., 1.] {
        for shadows in [-1., 0., 1.] {
            for uv in [DARK, [0.5, 0.5], BRIGHT] {
                let out = |ev: f32| ev + m.change(uv, ev, [highlights, shadows]);
                for i in -1200..200 {
                    let ev = i as f32 * 0.01;
                    assert!(
                        out(ev + 0.01) > out(ev),
                        "{highlights} {shadows} {uv:?} {ev}"
                    );
                }
            }
        }
    }
    // Lifting shadows keeps more of the texture than of the large step.
    let out = |uv, ev: f32| ev + m.change(uv, ev, [0., 1.]);
    let dark = m.tones.pivot - 2.;
    let texture = (out(DARK, dark + 0.1) - out(DARK, dark - 0.1)) / 0.2;
    let step = (out(BRIGHT, dark + 4.) - out(DARK, dark)) / 4.;
    assert!(texture > step + 0.1, "{texture} {step}");
    // Texture keeps all of its contrast where it sits at the local brightness.
    let [_, _, cell, texture] = m.map[m.map.len() / 2 + m.width / 5];
    let at = m.smoothed(DARK, cell + 0.05) - m.smoothed(DARK, cell - 0.05);
    assert!(texture > 0.99 && at < 0.02, "{texture} {at}");
    // Next to the step in the middle of the photo, the filter works alone.
    let [.., texture] = m.map[m.map.len() / 2 + m.width / 2];
    assert!(texture < 0.01, "{texture}");
}

#[test]
fn even_the_strongest_change_keeps_dark_below_bright() {
    // Bright spots all over a dark photo make the filter follow each pixel.
    let raw = synth_raw(264, 180, 16000, [2., 1., 1.5, 1.], None, |x, y| {
        if (x / 12 + y / 12) % 3 == 0 {
            15000
        } else {
            4 + (x % 7) as u16
        }
    });
    let m = model(&raw);
    let strength = m.tones.shadows.max(m.tones.highlights);
    let steepest = m.map.iter().map(|[slope, ..]| *slope).fold(0., f32::max);
    assert!(strength > 0.9 && steepest > 0.5, "{strength} {steepest}");
    for cell in (0..m.map.len()).step_by(97) {
        let uv = [
            ((cell % m.width) as f32 + 0.5) / m.width as f32,
            ((cell / m.width) as f32 + 0.5) / m.height as f32,
        ];
        for amounts in [[0., 1.], [-1., 0.], [-1., 1.], [1., 1.], [-1., -1.]] {
            let out = |ev: f32| ev + m.change(uv, ev, amounts);
            for i in -1300..100 {
                let ev = i as f32 * 0.01;
                assert!(out(ev + 0.01) > out(ev) - 1e-5, "{amounts:?} {uv:?} {ev}");
            }
        }
    }
}

#[test]
fn a_small_bright_subject_gets_more_recovery_without_reversing_tones() {
    // A bright stripe covers a tenth of an otherwise black frame.
    let cells = Cells {
        width: 120,
        height: 12,
        camera: (0..120 * 12)
            .map(|i| {
                [if (54..66).contains(&(i % 120)) {
                    0.5
                } else {
                    0.
                }; 3]
            })
            .collect(),
    };
    let mut m = Model::fit(&cells, [1., 0., 0.], None).unwrap();
    let center = [0.5, 0.5];
    let recovery = m.tones.recovery;
    assert!(recovery > 4.);
    assert_eq!(model(&photo()).tones.recovery, 0.);
    let settings = [[-0.5, 0.], [-0.5, 0.5], [-1., 1.], [0., 1.], [1., 0.]];
    let adjusted = settings.map(|a| m.change(center, -1., a));
    m.tones.recovery = 0.;
    let original = settings.map(|a| m.change(center, -1., a));
    m.tones.recovery = recovery;
    assert!(adjusted[0] < original[0] - 1.);
    assert!(adjusted[1] < original[1]);
    assert_eq!(adjusted[2..], original[2..]);

    // Check the transition between sky and subject at partial lifts too.
    for x in 44..=60 {
        let uv = [(x as f32 + 0.5) / 120., 0.5];
        for shadows in [-1., 0., 0.1, 0.25, 0.5, 0.75, 0.9, 1.] {
            let out = |ev: f32| ev + m.change(uv, ev, [-1., shadows]);
            for i in -1300..100 {
                let ev = i as f32 * 0.01;
                assert!(out(ev + 0.01) > out(ev), "{x} {shadows} {ev}");
            }
        }
    }
}

#[test]
fn black_colors_and_bad_values_stay_what_they_were() {
    let raw = photo();
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let m = model(&raw);
    let balance = Balance::new(&m, &head, &raw);
    let lift = balance.with_amounts(0., 100.);
    assert_eq!(lift.apply(9, 9, [0.; 3]), [0.; 3]);
    let [r, g, b] = lift.apply(9, 9, [0.008, 0.004, -0.002]);
    assert!(r > 0.008 && r == 2. * g && r == -4. * b);
    assert!(lift.apply(9, 9, [f32::NAN, 0.1, 0.1])[1].is_finite());
    let odd = [0.123, 0.456, 0.789];
    assert_eq!(balance.apply(9, 9, odd), odd);
    // The sum of masks and the global slider stops at 100.
    let color = [0.02; 3];
    assert_eq!(
        balance.with_amounts(0., 260.).apply(9, 9, color),
        lift.apply(9, 9, color)
    );
}

#[test]
fn a_flat_or_black_photo_is_safe() {
    for level in [0, 1, 700, 4096] {
        let raw = synth_raw(48, 36, 4096, [1.; 4], None, |_, _| level);
        let m = model(&raw);
        for ev in [-13., -6., 0., 3.] {
            let change = m.change(DARK, ev, [-1., 1.]);
            assert!(change.is_finite() && change.abs() < 12., "{level} {change}");
        }
    }
}

#[test]
fn zoom_crops_and_exposure_share_one_measurement() {
    let cpu = CpuRenderer::default();
    let mut raw = photo();
    for pattern in ["RGGB", XTRANS] {
        raw.metadata.cfa_pattern = pattern.into();
        if pattern == XTRANS {
            raw.metadata.black_levels = vec![0.; 36];
        }
        let edit = edits(-60., 80.);
        let full = cpu
            .render(&raw, &edit, &RenderParams::full())
            .unwrap()
            .image;
        let (x, y, w, h) = (96, 60, 72, 48);
        let params = RenderParams {
            downsample: 1,
            region: Some((x, y, w, h)),
        };
        let crop = cpu.render(&raw, &edit, &params).unwrap().image;
        // The edges of a crop can differ in the reconstruction of color.
        for j in 8..h - 8 {
            for i in 8..w - 8 {
                let a = (j * w + i) * 4;
                let b = ((j + y) * full.width + i + x) * 4;
                assert_eq!(
                    crop.rgba[a..a + 4],
                    full.rgba[b..b + 4],
                    "{pattern} {i} {j}"
                );
            }
        }
    }
}

#[test]
fn only_2_2_uses_the_model_and_its_stronger_masks() {
    let cpu = CpuRenderer::default();
    let raw = photo();
    let render = |edit: &DevelopSettings| {
        let image = cpu.render(&raw, edit, &RenderParams::full()).unwrap().image;
        image.rgba
    };
    let masked = |minor, shadows| {
        let mut edit = edits(0., 0.);
        edit.v2_minor = minor;
        edit.masks = vec![Mask {
            name: None,
            components: vec![MaskComponent::new(MaskGeometry::Rect {
                min: [0.; 2],
                max: [1.; 2],
                feather: 0.,
            })],
            adjustments: LocalAdjustments {
                shadows,
                ..Default::default()
            },
            opacity: 1.,
            invert: false,
        }];
        render(&edit)
    };
    let global = |minor, shadows| {
        render(&DevelopSettings {
            v2_minor: minor,
            ..edits(0., shadows)
        })
    };
    assert!(global(V2Minor::V2_1, 50.) != global(V2Minor::V2_2, 50.));
    assert!(masked(V2Minor::V2_2, 50.) == global(V2Minor::V2_2, 60.));
    assert!(masked(V2Minor::V2_2, 100.) == global(V2Minor::V2_2, 100.));
    assert!(masked(V2Minor::V2_1, 50.) == global(V2Minor::V2_1, 50.));
}

/// At high ISO a lifted black must not turn purple.
#[test]
fn the_sensor_offset_adds_no_color_to_a_lifted_gray() {
    let mut raw = photo();
    raw.metadata.iso = Some(12_800);
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let m = model(&raw);
    let offset = crate::dcp::sensor_offset(raw.metadata.iso);
    assert!(offset > 1e-4);
    let light = |c: Rgb| c.iter().zip(m.weights).map(|(v, w)| v * w).sum::<f32>();
    assert!(light(m.tint).abs() < 1e-8);
    // A dark gray under this white balance, plus the offset.
    let wb = [2., 1., 1.5];
    let camera = wb.map(|gain| 0.002 / gain + offset);
    let lifted = Balance::new(&m, &head, &raw)
        .with_amounts(0., 100.)
        .apply(9, 9, camera);
    let gain = light(lifted) / light(camera);
    assert!(gain > 1.5, "{gain}");
    let gray: Rgb = std::array::from_fn(|c| (lifted[c] - m.tint[c]) * wb[c]);
    let spread = gray.into_iter().fold(0., f32::max) / gray.into_iter().fold(1., f32::min);
    assert!(spread < 1.0001, "{gray:?}");
}

#[test]
fn positive_levels_leave_the_display_curve_only_with_v2_2_camera_tone() {
    use crate::render::ToneCurve;
    let cpu = CpuRenderer::default();
    let curve = |edit: &DevelopSettings, scene: bool| {
        ToneCurve::from_settings(edit, &cpu.calibration, scene.then_some(0.04), || None)
    };
    for minor in [V2Minor::V2_0, V2Minor::V2_1, V2Minor::V2_2] {
        let mut edit = DevelopSettings {
            v2_minor: minor,
            whites: 75.,
            blacks: 50.,
            ..edits(0., 0.)
        };
        assert!(curve(&edit, false).is_some());
        assert_eq!(curve(&edit, true).is_none(), minor == V2Minor::V2_2);
        edit.whites = -50.;
        let mixed = curve(&edit, true).unwrap();
        assert_eq!(mixed.whites, -0.5);
        assert_eq!(mixed.blacks, if minor == V2Minor::V2_2 { 0. } else { 0.5 });
        edit.blacks = -50.;
        assert_eq!(
            curve(&edit, true).unwrap().apply(0.35),
            curve(&edit, false).unwrap().apply(0.35)
        );
    }
}
