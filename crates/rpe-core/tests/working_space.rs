//! Reference colors for V1, V2 Linear and the separate wide-gamut comparisons.

use rpe_core::test_support::plain_v2;
use rpe_core::{
    color::{self, mat3_apply, WorkingSpace},
    render::wide,
    CpuRenderer, DecodedRaw, DevelopSettings, Profile, RenderParams, Renderer, Sharpen,
};

// GretagMacbeth ColorChecker Classic 2005, row order. D50 xyY from
// https://github.com/colour-science/colour/blob/develop/colour/characterisation/datasets/colour_checkers/chromaticity_coordinates.py
// (DATA_COLORCHECKER2005). Independent reference calculations in f64:
// xyY → XYZ, Bradford D50 → D65, CIELAB relative to D65 and standard
// XYZ → sRGB with negative channels clipped for the display column only.
// Each row holds XYZ D65, Lab D65, and expected 8-bit display RGB.
const PATCHES: [([f32; 3], [f32; 3], [u8; 3]); 24] = [
    (
        [0.11096, 0.099613, 0.067036],
        [37.773, 12.59, 13.739],
        [115, 81, 67],
    ),
    (
        [0.378471, 0.345929, 0.253277],
        [65.43, 16.854, 17.396],
        [199, 147, 129],
    ),
    (
        [0.172564, 0.186074, 0.340275],
        [50.225, -2.329, -21.542],
        [91, 122, 156],
    ),
    (
        [0.104504, 0.131845, 0.06905],
        [43.04, -14.947, 22.037],
        [90, 108, 64],
    ),
    (
        [0.247001, 0.232871, 0.44296],
        [55.367, 11.457, -25.148],
        [130, 128, 176],
    ),
    (
        [0.302971, 0.42062, 0.455633],
        [70.914, -33.075, 0.257],
        [92, 190, 172],
    ),
    (
        [0.385033, 0.304432, 0.06509],
        [62.035, 33.605, 56.341],
        [224, 124, 47],
    ),
    (
        [0.134046, 0.116511, 0.396617],
        [40.656, 16.053, -45.152],
        [68, 91, 170],
    ),
    (
        [0.285535, 0.189465, 0.13473],
        [50.624, 47.696, 15.207],
        [198, 82, 97],
    ),
    (
        [0.086737, 0.064187, 0.143062],
        [30.445, 24.913, -21.598],
        [94, 58, 106],
    ),
    (
        [0.333388, 0.440894, 0.114254],
        [72.288, -27.932, 57.887],
        [159, 189, 63],
    ),
    (
        [0.459981, 0.427504, 0.077702],
        [71.385, 15.897, 67.707],
        [230, 162, 39],
    ),
    (
        [0.077709, 0.060622, 0.283942],
        [29.569, 20.593, -49.21],
        [35, 63, 147],
    ),
    (
        [0.142843, 0.231525, 0.10216],
        [55.229, -41.188, 31.928],
        [67, 149, 74],
    ),
    (
        [0.20631, 0.121636, 0.051255],
        [41.475, 52.753, 26.881],
        [180, 49, 57],
    ),
    (
        [0.557824, 0.588769, 0.090652],
        [81.224, -0.445, 80.296],
        [238, 198, 20],
    ),
    (
        [0.307289, 0.199054, 0.313106],
        [51.73, 51.228, -15.234],
        [193, 84, 151],
    ),
    (
        [0.145103, 0.197569, 0.409177],
        [51.561, -23.984, -27.842],
        [0, 136, 170],
    ),
    (
        [0.86461, 0.912882, 0.975885],
        [96.529, -0.57, 1.184],
        [245, 245, 243],
    ),
    (
        [0.557921, 0.589537, 0.645759],
        [81.266, -0.603, -0.335],
        [200, 202, 202],
    ),
    (
        [0.343392, 0.363328, 0.399743],
        [66.773, -0.669, -0.496],
        [161, 163, 163],
    ),
    (
        [0.181835, 0.191532, 0.210043],
        [50.866, -0.111, -0.275],
        [121, 121, 122],
    ),
    (
        [0.083643, 0.088379, 0.100214],
        [35.67, -0.317, -1.213],
        [82, 84, 86],
    ),
    (
        [0.029599, 0.031127, 0.035479],
        [20.49, 0.025, -0.967],
        [49, 49, 51],
    ),
];

// An ideal XYZ sensor after white balance measures XYZ divided by D65.
const D65: [f32; 3] = [0.95047, 1.0, 1.08883];
const IDENTITY: [[f32; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

fn sensor(xyz: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| xyz[i] / D65[i])
}

#[test]
fn colorchecker_linear_transform_keeps_signed_color_within_delta_e_tolerance() {
    let space = WorkingSpace::default();
    assert_eq!(space, WorkingSpace::LinearSrgb);
    let matrix = space.camera_matrix(&IDENTITY);
    let white = mat3_apply(&space.to_xyz_matrix(), [1.; 3]);
    for (actual, expected) in white.into_iter().zip(D65) {
        assert!((actual - expected).abs() < 1e-6);
    }
    for (n, (xyz, expected, _)) in PATCHES.iter().enumerate() {
        let rgb = mat3_apply(&matrix, sensor(*xyz));
        if n == 17 {
            assert!(rgb[0] < 0.0, "cyan is outside sRGB");
        }
        let lab = color::linear_srgb_to_lab(rgb);
        let delta_e = lab
            .iter()
            .zip(expected)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f32>()
            .sqrt();
        assert!(delta_e < 0.02, "patch {}: ΔE76 = {delta_e}", n + 1);
    }
}

fn bayer_colorchecker() -> DecodedRaw {
    // Each 4×4 tile maps to one preview pixel. This tests the real render
    // path without interpolation between adjacent, differently colored tiles.
    let samples = (0..24 * 16)
        .map(|i| {
            let (x, y) = (i % 24, i / 24);
            let patch = (y / 4) * 6 + x / 4;
            let channel = (x % 2) + (y % 2);
            (sensor(PATCHES[patch].0)[channel] * 65535.0).round() as u16
        })
        .collect();
    DecodedRaw {
        metadata: serde_json::from_str(
            r#"{
            "make":"test","model":"XYZ","orientation":"Normal","width":24,"height":16,
            "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
            "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
        }"#,
        )
        .unwrap(),
        width: 24,
        height: 16,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

#[test]
fn linear_profile_renders_synthetic_bayer_colorchecker() {
    let raw = bayer_colorchecker();
    let settings = DevelopSettings {
        profile: Profile::Linear,
        sharpen: Sharpen {
            amount: 0.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let params = RenderParams {
        downsample: 4,
        ..Default::default()
    };
    let image = CpuRenderer::default()
        .render(&raw, &settings, &params)
        .unwrap()
        .image;
    assert_eq!((image.width, image.height), (6, 4));
    for (n, px) in image.rgba.chunks_exact(4).enumerate() {
        let expected = PATCHES[n].2;
        for (actual, reference) in px.iter().zip(expected) {
            assert!(
                actual.abs_diff(reference) <= 1,
                "patch {}: {px:?} vs {expected:?}",
                n + 1
            );
        }
    }
}

#[test]
fn calibrated_camera_is_an_explicit_per_call_v2_trial() {
    let cpu = CpuRenderer::default();
    let raw = bayer_colorchecker();
    let head = cpu
        .working_image(
            &raw,
            &RenderParams {
                downsample: 4,
                region: None,
            },
            None,
        )
        .unwrap();
    let mut edit = DevelopSettings {
        color_nr: 0.,
        ..Default::default()
    };
    edit.sharpen.amount = 0.;
    let render = |s: &DevelopSettings| wide::render_camera_working(&cpu, &head, &raw, s, None);
    let standard = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap().rgba;
    let legacy = standard(&edit);
    assert!(render(&edit).is_err());
    assert_eq!(legacy, standard(&edit));
    plain_v2(&mut edit);
    let baseline = standard(&edit);
    let scalar = wide::render_working(&cpu, &head, &raw, &edit, WIDE, None)
        .unwrap()
        .unwrap();
    let trial = render(&edit).unwrap().unwrap();
    assert!(trial.diagnostics.is_some());
    assert_eq!((trial.image.width, trial.image.height), (6, 4));
    let difference = |rgba: &[u8]| {
        rgba.iter()
            .zip(&baseline)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum::<u32>()
    };
    assert!(difference(&trial.image.rgba) < difference(&scalar.image.rgba));
    assert_eq!(baseline, standard(&edit));
    assert_eq!(
        scalar.image.rgba,
        wide::render_working(&cpu, &head, &raw, &edit, WIDE, None)
            .unwrap()
            .unwrap()
            .image
            .rgba
    );

    edit.exposure = 2.;
    let bright = render(&edit).unwrap().unwrap();
    assert_ne!(bright.image.rgba, trial.image.rgba);
    assert!(bright.diagnostics.unwrap().rolled_off > 0);
    edit.set_adaptive_tone(true);
    edit.highlights = -100.;
    assert_ne!(
        render(&edit).unwrap().unwrap().image.rgba,
        bright.image.rgba
    );
    edit.saturation = -100.;
    let neutral = render(&edit).unwrap().unwrap();
    for p in neutral.image.rgba.chunks_exact(4) {
        assert!(p[0].abs_diff(p[1]) <= 1 && p[2].abs_diff(p[1]) <= 1 && p[3] == 255);
    }
}

#[test]
fn calibrated_camera_trial_rejects_unsupported_edits_and_honors_cancellation() {
    let cpu = CpuRenderer::default();
    let raw = bayer_colorchecker();
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
        .unwrap();
    assert!(wide::render_camera_working(&cpu, &head, &raw, &edit, None)
        .unwrap()
        .is_some());
    let cancel = std::sync::atomic::AtomicBool::new(true);
    assert!(
        wide::render_camera_working(&cpu, &head, &raw, &edit, Some(&cancel))
            .unwrap()
            .is_none()
    );
    let reject = |s: &DevelopSettings| {
        assert!(wide::render_camera_working(&cpu, &head, &raw, s, None).is_err())
    };
    edit.profile = Profile::Linear;
    reject(&edit);
    edit.profile = Profile::Camera;
    edit.dcp_camera_tone = true;
    reject(&edit);
    edit.dcp_camera_tone = false;
    edit.float_sharpen = true;
    reject(&edit);
    edit.float_sharpen = false;
    edit.spatial_dehaze = true;
    reject(&edit);
    edit.spatial_dehaze = false;
    edit.color_grade.global.sat = 25.;
    reject(&edit);
    edit.color_grade = Default::default();
    edit.ai_denoise.enabled = true;
    reject(&edit);
    edit.ai_denoise.enabled = false;
    edit.masks.push(rpe_core::develop::Mask::from_geometry(
        rpe_core::develop::MaskGeometry::Linear {
            start: [0., 0.],
            end: [1., 0.],
        },
    ));
    reject(&edit);
}

#[test]
fn v1_preserves_original_matrix_and_display_operations_bit_for_bit() {
    let space = WorkingSpace::LinearSrgb;
    let camera = [[0.7, -0.2, 0.05], [-0.1, 1.1, 0.2], [0.15, 0.25, 0.8]];
    let old = color::normalize_rows(color::mat3_mul(&camera, &color::SRGB_TO_XYZ_D65));
    assert_eq!(space.camera_matrix(&camera), color::invert3(&old).unwrap());
    assert_eq!(space.camera_matrix(&[[0.0; 3]; 3]), IDENTITY);
    for rgb in [[-0.1, 0.0, 0.0031308], [0.18, 0.55, 1.0], [1.5, 0.8, 0.2]] {
        let old = color::clip_highlights(rgb).map(color::srgb_gamma);
        assert_eq!(
            space.encode_srgb(rgb).map(f32::to_bits),
            old.map(f32::to_bits)
        );
    }
}

const WIDE: WorkingSpace = WorkingSpace::LinearProPhoto;

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for (a, e) in actual.into_iter().zip(expected) {
        assert!((a - e).abs() < 2e-6, "{actual:?} vs {expected:?}");
    }
}

#[test]
fn prophoto_adapts_d65_camera_patches_and_retains_headroom() {
    let camera = WIDE.camera_matrix(&IDENTITY);
    close(
        mat3_apply(&WIDE.to_xyz_matrix(), [1.; 3]),
        [0.9642957, 1., 0.8251046],
    );
    for level in [-0.05, 0., 0.18, 1., 1.75] {
        let rgb = mat3_apply(&camera, [level; 3]);
        close(rgb, [level; 3]);
        close(WIDE.to_linear_srgb(rgb), [level; 3]);
    }

    // Independent f64 values from Bradford adaptation of D65 XYZ to D50
    // (xy 0.3457, 0.3585), then the inverse RIMM matrix. The cyan patch
    // is inside ProPhoto despite the negative sRGB red component.
    let rgb = mat3_apply(&camera, sensor(PATCHES[17].0));
    close(rgb, [0.11797204, 0.22333297, 0.37491938]);
    close(
        WIDE.to_linear_srgb(rgb),
        [-0.03747891, 0.24700193, 0.40035707],
    );
    let srgb = WorkingSpace::LinearSrgb.camera_matrix(&IDENTITY);
    for (xyz, _, _) in PATCHES {
        let input = sensor(xyz);
        let wide = mat3_apply(&camera, input);
        let reference = mat3_apply(&srgb, input);
        close(WIDE.to_linear_srgb(wide), reference);
        if reference.iter().all(|v| (0.0..=1.0).contains(v)) {
            close(WIDE.encode_srgb(wide), reference.map(color::srgb_gamma));
        }
    }
}

#[test]
fn dcp_forward_transform_targets_d50_without_a_second_adaptation() {
    // Synthetic white-balanced DCP with RIMM camera primaries. Its
    // ForwardMatrix is already in D50 and should cancel on entry.
    let forward = [
        [0.7977666, 0.1351813, 0.031347733],
        [0.28807482, 0.7118352, 0.00008993694],
        [0., 0., 0.8251046],
    ];
    let to_wide = WIDE.forward_matrix(&forward);
    let to_srgb = WorkingSpace::LinearSrgb.forward_matrix(&forward);
    for pixel in [[0.1, 0.4, 0.9], [1.; 3], [1.3, -0.2, 0.5]] {
        close(mat3_apply(&to_wide, pixel), pixel);
        close(mat3_apply(&to_srgb, pixel), WIDE.to_linear_srgb(pixel));
        assert_eq!(WorkingSpace::LinearSrgb.to_linear_srgb(pixel), pixel);
    }
}

#[test]
fn gamut_mapping_preserves_linear_hue_and_luminance_at_both_bounds() {
    // Independent intersections of the constant-Y hue ray with the sRGB cube.
    for (pixel, expected) in [
        ([1., 0., 0.], [1., 0.06233685, 0.15360458]),
        ([0., 1., 0.], [0., 0.97121835, 0.2846261]),
        ([0., 0., 1.], [0., 0.01555238, 0.07518227]),
        ([1., 0.4, 0.08], [1., 0.4441212, 0.35221478]),
        ([0.1, 0.8, 1.2], [0., 0.7729767, 0.91424674]),
    ] {
        let src = WIDE.to_linear_srgb(pixel);
        let dst = WIDE.encode_srgb(pixel).map(color::srgb_linearize);
        close(dst, expected);
        let luma = |v| mat3_apply(&color::SRGB_TO_XYZ_D65, v)[1];
        assert!((luma(src) - luma(dst)).abs() < 1e-6);
        let cross = (dst[0] - dst[1]) * (src[2] - src[1]) - (src[0] - src[1]) * (dst[2] - dst[1]);
        assert!(cross.abs() < 2e-6);
    }
    close(WIDE.encode_srgb([2.; 3]), [1.; 3]);
    close(WIDE.encode_srgb([-0.1; 3]), [0.; 3]);
    for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(WIDE.encode_srgb([v, 0.1, 0.2]), [0.; 3]);
    }
}

#[test]
fn wide_linear_uses_the_selected_space_only_for_opted_in_v2_linear_edits() {
    let cpu = CpuRenderer::default();
    let raw = bayer_colorchecker();
    let params = RenderParams {
        downsample: 4,
        region: None,
    };
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let render = |s: &DevelopSettings| {
        cpu.render_working_checked(&head, &raw, s, None)
            .unwrap()
            .unwrap()
            .rgba
    };
    let mut s = DevelopSettings {
        profile: Profile::Linear,
        color_nr: 0.,
        ..Default::default()
    };
    s.sharpen.amount = 0.;
    let legacy = render(&s);
    assert!(!s.set_working_space(WIDE));
    assert_eq!(legacy, render(&s));
    plain_v2(&mut s);
    let ordinary = render(&s);
    assert_eq!(ordinary, legacy);
    assert!(s.set_working_space(WIDE));
    let actual = render(&s);
    assert_ne!(actual, ordinary);
    let matrix = WIDE.camera_matrix(&raw.metadata.color_matrix);
    for (cam, pixel) in head.camera_rgb().iter().zip(actual.chunks_exact(4)) {
        let wide_rgb = mat3_apply(&matrix, *cam);
        // Gamut compression must preserve the target display luminance.
        // Compare the rendered chart against independently rolled D65 Y,
        // allowing for the final eight-bit rounding.
        let rgb = WIDE.to_linear_srgb(wide_rgb);
        let y = mat3_apply(&color::SRGB_TO_XYZ_D65, rgb)[1];
        let d = (y - 0.825).max(0.);
        let target = y.min(0.825) + d / (1. + d / 0.175);
        let actual_rgb = std::array::from_fn(|i| color::srgb_linearize(f32::from(pixel[i]) / 255.));
        let actual_y = mat3_apply(&color::SRGB_TO_XYZ_D65, actual_rgb)[1];
        assert!((actual_y - target).abs() < 0.0045);
        if rgb.iter().all(|&v| v > 0.15 && v < 0.65) {
            for (v, code) in rgb.into_iter().zip(pixel) {
                assert!((color::srgb_gamma(v) * 255. - f32::from(*code)).abs() <= 0.51);
            }
        }
    }
    let scalar = wide::Pipeline::prepare(&cpu, &head, &raw, &s, None)
        .unwrap()
        .unwrap();
    // The explicit scalar experiment also accepts this head. It must not
    // transform the camera matrix into ProPhoto a second time.
    close(
        scalar.working_pixel(0, 0, head.camera_rgb()[0]),
        mat3_apply(&matrix, head.camera_rgb()[0]),
    );
    assert_eq!(actual, cpu.render(&raw, &s, &params).unwrap().image.rgba);
    s.saturation = -100.;
    s.vibrance = -100.;
    for p in render(&s).chunks_exact(4) {
        assert_eq!(p, &[p[0], p[0], p[0], 255]);
    }
    s.saturation = 0.;
    s.vibrance = 0.;
    assert!(s.set_working_space(WorkingSpace::LinearSrgb));
    assert_eq!(ordinary, render(&s));
    s.set_profile(Profile::Camera);
    let camera = render(&s);
    assert!(!s.set_working_space(WIDE));
    assert_eq!(camera, render(&s));
}
