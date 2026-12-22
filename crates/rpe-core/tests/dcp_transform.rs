//! Exercise the public camera transform with synthetic characterizations.
use rpe_core::{
    color::{cct_to_xyz, invert3, mat3_apply, srgb_gamma, WorkingSpace, SRGB_TO_XYZ_D65},
    dcp::{Calibration, CameraInput, CameraProfile, CameraWhite, Encoding, HsvTable},
    metadata::IDENTITY_COLOR_MATRIX as ID,
};

#[path = "dcp_transform/scene.rs"]
mod scene;

fn profile() -> CameraProfile {
    CameraProfile {
        unique_camera_model: "Test Camera".into(),
        name: "Synthetic".into(),
        copyright: None,
        calibration_signature: None,
        embed_policy: None,
        primary: Calibration {
            illuminant: 17,
            color_matrix: ID,
            forward_matrix: Some(WorkingSpace::LinearProPhoto.to_xyz_matrix()),
            hue_sat_map: None,
        },
        secondary: None,
        baseline_exposure_offset: None,
        look_table: None,
        tone_curve: None,
    }
}

fn camera(white: [f32; 3]) -> CameraInput {
    CameraInput::new("TEST camera".into(), CameraWhite::Neutral(white))
}

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 0.00005, "{actual:?} vs {expected:?}");
    }
}

#[test]
fn calibrate_before_wb_and_only_if_signature_matches() {
    let mut p = profile();
    p.calibration_signature = Some("Unit".into());
    let mut input = camera([3., 4., 1.]);
    input.analog_balance = [2., 1., 0.5];
    input.calibration[0][0][1] = 0.125;
    input.calibration_signature = "Unit".into();
    let t = p.transform(&input).unwrap();
    close(t.neutral, [0.75, 1., 0.25]);
    close(t.linear_prophoto(t.neutral), [1.; 3]);
    // Undo AnalogBalance then subtract 1/8 green from reference red.
    // The reference neutral is [0.25,1,0.5].
    close(t.linear_prophoto([0.3, 0.2, 0.2]), [0.5, 0.2, 0.8]);
    close(t.linear_prophoto([1., -1., 0.]), [2.5, -1., 0.]);
    input.calibration_signature = "unit".into();
    let t = p.transform(&input).unwrap();
    close(t.linear_prophoto([0.3, 0.2, 0.2]), [0.4, 0.2, 0.8]);
}

#[test]
fn missing_forward_uses_bradford_to_adapt_actual_white() {
    // Treat raw pixels as linear sRGB. A conversion to ProPhoto and back
    // must recover the primaries as well as the neutral.
    let mut p = profile();
    p.primary.forward_matrix = None;
    p.primary.color_matrix = invert3(&SRGB_TO_XYZ_D65).unwrap();
    let t = p.transform(&camera([1.; 3])).unwrap();
    close(t.linear_prophoto([0.6; 3]), [0.6; 3]);
    for sample in ID {
        close(
            WorkingSpace::LinearProPhoto.to_linear_srgb(t.linear_prophoto(sample)),
            sample,
        );
    }
    assert!((t.temperature - 6500.).abs() < 60.);
}

#[test]
fn neutral_inversion_recovers_same_blend_as_explicit_xy() {
    let mut p = profile();
    let mut second = p.primary.clone();
    second.illuminant = 21;
    second.color_matrix[2][2] = 1.15;
    p.secondary = Some(second);
    let xyz = cct_to_xyz(4800., 0.);
    let sum = xyz.iter().sum::<f32>();
    let mut input = CameraInput::new(
        "Test Camera".into(),
        CameraWhite::Xy([xyz[0] / sum, xyz[1] / sum]),
    );
    input.calibration[1][0][1] = 0.05;
    let a = p.transform(&input).unwrap();
    assert!((a.temperature - 4800.).abs() < 2.);
    let mut predicted = mat3_apply(&a.prepared.color_matrix, xyz);
    predicted[0] += a.prepared.secondary_weight * 0.05;
    let peak = predicted.into_iter().fold(0., f32::max);
    close(a.neutral, predicted.map(|v| v / peak));
    input.white = CameraWhite::Neutral(a.neutral);
    let b = p.transform(&input).unwrap();
    assert!((a.temperature - b.temperature).abs() < 2.);
    close(b.linear_prophoto(a.neutral), [1.; 3]);
    close(
        b.linear_prophoto([0.1, 0.3, 0.7]),
        a.linear_prophoto([0.1, 0.3, 0.7]),
    );
}

fn table(shift: f32) -> HsvTable {
    HsvTable {
        dimensions: [1, 2, 1],
        encoding: Encoding::Linear,
        cells: vec![[0., 1., 1.], [shift, 1., 1.]],
    }
}

#[test]
fn identity_look_retains_bright_color_separation_through_white() {
    for ev in [-1., 1.] {
        let mut input = camera([1.; 3]);
        input.baseline_exposure = Some(ev);
        let plain = profile();
        let bare = plain.transform(&input).unwrap();
        for encoding in [Encoding::Linear, Encoding::Srgb] {
            let mut p = profile();
            p.look_table = Some(HsvTable {
                dimensions: [1, 2, 2],
                encoding,
                cells: vec![[0., 1., 1.]; 4],
            });
            let t = p.transform(&input).unwrap();
            for i in 0..=160 {
                let v = i as f32 / 100.;
                for exposed in [[v, 0.55, 0.4], [0.4, 0.55, v], [-0.02, 0.55, v], [v; 3]] {
                    let sample = exposed.map(|x| x / ev.exp2());
                    close(t.render_srgb(sample), bare.render_srgb(sample));
                }
            }
            let code = |v| {
                t.render_srgb([v, 0.275, 0.2])
                    .map(|c| (c * 255.).round() as u8)
            };
            assert_ne!(code(0.55), code(0.8));
            if ev == 1. {
                assert_eq!(code(0.55), [255, 206, 203]);
                assert_eq!(code(0.8), [255, 229, 230]);
            }
            close(t.render_srgb([4.; 3]), [1.; 3]);
        }
    }
}

#[test]
fn a_colored_look_uses_the_top_plane_and_restores_headroom_only_without_a_curve() {
    let mut p = profile();
    let mut map = table(120.);
    map.dimensions[2] = 2;
    map.cells.splice(0..0, [[0., 1., 1.]; 2]);
    p.look_table = Some(map);
    let input = camera([1.; 3]);
    let display = |v| WorkingSpace::LinearProPhoto.encode_srgb([0., v, 0.]);
    let t = p.transform(&input).unwrap();
    close(t.render_srgb([1.6, 0., 0.]), display(1.6));
    let white = t.render_srgb([1., 0., 0.]);
    for peak in [0.999999, 1.000001] {
        close(t.render_srgb([peak, 0., 0.]), white);
    }
    p.tone_curve = Some(vec![[0., 0.], [1., 1.]]);
    let with_curve = p.transform(&input).unwrap();
    close(with_curve.render_srgb([1.6, 0., 0.]), display(1.));
}

#[test]
fn baseline_ev_combines_once_before_look_and_tone() {
    let mut p = profile();
    let mut input = camera([1.; 3]);
    input.baseline_exposure = Some(1.5);
    p.baseline_exposure_offset = Some(-0.5);
    p.primary.hue_sat_map = Some(table(120.));
    p.look_table = Some(table(120.));
    p.tone_curve = Some(vec![[0., 0.], [0.5, 0.75], [1., 1.]]);
    let t = p.transform(&input).unwrap();
    assert_eq!(t.baseline_ev, 1.);
    close(t.linear_prophoto([0.125; 3]), [0.125; 3]);
    close(t.render_srgb([0.125; 3]), [srgb_gamma(0.421875); 3]);
    close(
        t.render_srgb([0.125, 0., 0.]),
        WorkingSpace::LinearProPhoto.encode_srgb([0., 0., 0.421875]),
    );
    input.baseline_exposure = Some(-1.5);
    // Camera corrections preserve values above SDR white for negative EV.
    let t = p.transform(&input).unwrap();
    close(t.render_srgb([2.; 3]), [srgb_gamma(0.75); 3]);
}

#[test]
fn reject_other_bodies_and_invalid_color_inputs() {
    let p = profile();
    let mut bad = camera([1.; 3]);
    bad.unique_camera_model = "Camera".into();
    assert!(p.transform(&bad).is_err());
    for n in [[1., 0., 1.], [f32::NAN, 1., 1.], [-1., 1., 1.]] {
        assert!(p.transform(&camera(n)).is_err());
    }
    let mut bad = camera([1.; 3]);
    bad.white = CameraWhite::Xy([0.6, 0.5]);
    assert!(p.transform(&bad).is_err());
    let mut bad = camera([1.; 3]);
    bad.calibration[0][1] = [0.; 3];
    assert!(p.transform(&bad).is_err());
    let mut bad = camera([1.; 3]);
    bad.baseline_exposure = Some(300.);
    assert!(p.transform(&bad).is_err());
    bad.baseline_exposure = None;
    bad.analog_balance[0] = -1.;
    assert!(p.transform(&bad).is_err());
}

fn dual_profile() -> CameraProfile {
    let mut p = profile();
    p.primary.color_matrix = [
        [0.72, -0.14, -0.08],
        [-0.30, 1.18, 0.14],
        [-0.04, 0.02, 0.61],
    ];
    let mut second = p.primary.clone();
    second.illuminant = 21;
    second.color_matrix[0][0] = 0.665;
    second.color_matrix[2][2] = 0.675;
    p.secondary = Some(second);
    p
}

#[test]
fn dual_illuminant_neutral_round_trips_near_the_warm_endpoint() {
    let p = dual_profile();
    // A small tint offset made the old inverse alternate between two
    // nearby temperatures for this perfectly valid camera neutral.
    let xy = CameraInput::new(
        p.unique_camera_model.clone(),
        CameraWhite::Xy([0.43845725, 0.41089046]),
    );
    let direct = p.transform(&xy).unwrap();
    let inverse = p.transform(&camera(direct.neutral)).unwrap();
    assert!((direct.temperature - inverse.temperature).abs() < 1.);
    assert!((direct.prepared.secondary_weight - inverse.prepared.secondary_weight).abs() < 0.001);
    close(inverse.linear_prophoto(direct.neutral), [1.; 3]);
}

#[test]
fn dual_illuminant_custom_steps_render_in_preview_and_full() {
    use rpe_core::{
        dcp::{ProfileId, ResolvedProfile},
        CpuRenderer, DecodedRaw, DevelopSettings, Profile, RenderParams, Renderer, WhiteBalance,
    };

    let p = dual_profile();
    let raw = DecodedRaw {
        metadata: serde_json::from_value(serde_json::json!({
            "make":"Test", "model":"Camera", "orientation":"Normal", "width":32, "height":16,
            "cfa_pattern":"RGGB", "bits_per_sample":12, "white_level":4096,
            "black_levels":[0,0,0,0], "wb_coeffs":[2.,1.,1.6,1.],
            "color_matrix":p.primary.color_matrix,
        }))
        .unwrap(),
        width: 32,
        height: 16,
        samples: vec![512; 512],
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    };
    let id = ProfileId::from_sha256([0xab; 32]);
    let input = camera([0.5, 1., 0.625]);
    let bound = ResolvedProfile::new(id, p, input, &raw).unwrap();
    let cpu = CpuRenderer {
        dcp: Some(bound.into()),
        ..Default::default()
    };
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.set_profile(Profile::Dcp(id));
    let params = RenderParams::full();
    let head = cpu
        .working_image_for_settings(&raw, &params, &s, None)
        .unwrap();
    // The two tinted edits cross the 4000 K polynomial boundary.
    for (center, tint) in [(3080., 0.), (3160., 0.), (4450., 10.), (4290., 30.)] {
        let frames = [-1., 0., 1.].map(|dt| {
            s.white_balance = WhiteBalance::Custom {
                temperature: center + dt,
                tint,
            };
            let preview = cpu
                .render_working_checked(&head, &raw, &s, None)
                .unwrap()
                .unwrap();
            assert_eq!(preview, cpu.render(&raw, &s, &params).unwrap().image);
            preview
        });
        for pair in frames.windows(2) {
            assert!(pair[0]
                .rgba
                .iter()
                .zip(&pair[1].rgba)
                .all(|(a, b)| a.abs_diff(*b) <= 1));
        }
    }
}

#[test]
fn neutral_inversion_recovers_tinted_dual_white_chromaticity() {
    let p = dual_profile();
    for t in (2800..=6700).step_by(100) {
        for tint in [-30., -10., 0., 10., 30.] {
            let xyz = cct_to_xyz(t as f32, tint);
            let sum = xyz.iter().sum::<f32>();
            let xy = [xyz[0] / sum, xyz[1] / sum];
            let known = p
                .transform(&CameraInput::new(
                    p.unique_camera_model.clone(),
                    CameraWhite::Xy(xy),
                ))
                .unwrap();
            let recovered = p.transform(&camera(known.neutral)).unwrap();
            // The selected blend must also explain the original white with
            // its tint. A neutral swatch alone would pass for any blend.
            let m = invert3(&recovered.prepared.color_matrix).unwrap();
            let white = mat3_apply(&m, known.neutral);
            let sum = white.iter().sum::<f32>();
            let error = (white[0] / sum - xy[0]).hypot(white[1] / sum - xy[1]);
            assert!(error < 0.00005, "xy error {error} at {t} K, tint {tint}");
        }
    }
}

#[test]
fn unstable_dual_profile_does_not_accept_an_arbitrary_blend() {
    let mut p = profile();
    // This pair forces the iteration to jump between illuminants. It
    // never settles on a self-consistent temperature in either precision.
    p.primary.illuminant = 18;
    let mut second = p.primary.clone();
    second.illuminant = 23;
    second.color_matrix[2][2] = 4.;
    p.secondary = Some(second);
    let mut n = cct_to_xyz(4950., 0.);
    n[2] *= 2.5;
    assert!(p.transform(&camera(n)).is_err());
}
