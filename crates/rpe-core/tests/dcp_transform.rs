//! Exercise the public camera transform with synthetic characterizations.
use rpe_core::{
    color::{cct_to_xyz, invert3, mat3_apply, srgb_gamma, WorkingSpace, SRGB_TO_XYZ_D65},
    dcp::{Calibration, CameraInput, CameraProfile, CameraWhite, Encoding, HsvTable},
    metadata::IDENTITY_COLOR_MATRIX as ID,
};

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
