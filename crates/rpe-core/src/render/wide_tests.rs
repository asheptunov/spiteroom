use super::super::tests::synth_raw;
use super::*;
use crate::test_support::plain_v2;

fn fixture() -> (CpuRenderer, DecodedRaw, WorkingImage, DevelopSettings) {
    let raw = synth_raw(64, 48, 4095, [1.; 4], None, |x, y| {
        if x < 32 {
            700
        } else {
            [[4000, 1100], [1100, 750]][y % 2][x % 2]
        }
    });
    let cpu = CpuRenderer::default();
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
    let settings = DevelopSettings {
        profile: Profile::Linear,
        color_nr: 0.,
        sharpen: crate::Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    };
    (cpu, raw, head, settings)
}

fn in_wide(rgb: [f32; 3]) -> [f32; 3] {
    color::mat3_apply(&color::invert3(&WIDE.to_linear_srgb_matrix()).unwrap(), rgb)
}

fn luma(rgb: [f32; 3]) -> f32 {
    color::mat3_apply(&color::SRGB_TO_XYZ_D65, rgb)[1]
}

fn close(a: [f32; 3], b: [f32; 3]) {
    assert!(
        a.iter().zip(b).all(|(x, y)| (*x - y).abs() < 3e-6),
        "{a:?} vs {b:?}"
    );
}

#[test]
fn primaries_round_trip_and_interior_patches_pass_unchanged() {
    let (cpu, raw, head, settings) = fixture();
    let pipeline = Pipeline::prepare(&cpu, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    let camera = WIDE.camera_matrix(&raw.metadata.color_matrix);
    for patch in [
        [1., 0., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        [0.1, 0.9, 0.4],
        [1.4, -0.2, 3.],
    ] {
        close(WIDE.to_linear_srgb(in_wide(patch)), patch);
        close(
            color::mat3_apply(&WorkingSpace::LinearSrgb.to_linear_srgb_matrix(), patch),
            patch,
        );
        close(
            pipeline.working_pixel(0, 0, patch),
            color::mat3_apply(&camera, patch),
        );
    }
    for patch in [[0.21, 0.3, 0.5], [0.1, 0.35, 0.25], [0.5, 0.15, 0.1]] {
        let output = compress_output(in_wide(patch)).unwrap();
        assert!(!output.compressed && !output.rolled_off);
        close(output.linear_srgb, patch);
    }
}

#[test]
fn neutral_ramp_remains_ordered_including_above_one() {
    let mut last = 0.;
    for v in [0.01, 0.18, 0.5, 0.89, 0.91, 1., 1.5, 2., 4., 16.] {
        let mapped = compress_output([v; 3]).unwrap();
        assert_eq!(mapped.rolled_off, v > 0.9);
        assert!(!mapped.compressed);
        let out = mapped.linear_srgb;
        close(out, [out[1]; 3]);
        assert!(out[1] > last && out[1] < 1.);
        last = out[1];
    }
}

#[test]
fn gamut_compression_preserves_hue_and_luma_through_both_bounds() {
    for patch in [
        [1., 0., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        [1., 0.4, 0.08],
        [0.1, 0.8, 1.2],
        [2., 1., 0.2],
    ] {
        let src = WIDE.to_linear_srgb(patch);
        let mapped = compress_output(patch).unwrap();
        assert!(mapped.compressed && !mapped.mapped_to_black);
        let dst = mapped.linear_srgb;
        assert!(dst.iter().all(|v| *v > 0.0 && *v < 1.0), "{dst:?}");
        if mapped.rolled_off {
            assert!(luma(dst) < luma(src));
        } else {
            assert!((luma(dst) - luma(src)).abs() < 1e-6);
        }
        let cross = (dst[0] - dst[1]) * (src[2] - src[1]) - (src[0] - src[1]) * (dst[2] - dst[1]);
        assert!(cross.abs() < 2e-6);
        assert!((dst[0] - dst[1]) * (src[0] - src[1]) > 0.);
    }
}

#[test]
fn radial_sweep_distinguishes_colors_beyond_the_same_cube_face() {
    let [wr, wg, _] = color::SRGB_TO_XYZ_D65[1];
    let mut previous = 0.5;
    for i in 1..=400 {
        let distance = i as f32 * 0.005;
        let patch = [0.5 + distance, 0.5 - distance * wr / wg, 0.5];
        let out = compress_output(in_wide(patch)).unwrap().linear_srgb;
        assert!(
            out[0] > previous && out[0] - previous < 0.00501,
            "{i} {out:?}"
        );
        previous = out[0];
    }
}

#[test]
fn black_and_unrepresentable_colors_are_distinguished() {
    assert!(!compress_output([0.; 3]).unwrap().mapped_to_black);
    let impossible = compress_output([-0.2, -0.1, 0.3]).unwrap();
    assert!(impossible.mapped_to_black);
    assert_eq!(impossible.linear_srgb, [0.; 3]);
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(compress_output([bad, 0., 0.]).is_err());
    }
}

#[test]
fn tone_and_saturation_operate_on_signed_headroom_before_mapping() {
    let (cpu, raw, head, mut settings) = fixture();
    let sample = |s: &DevelopSettings, input| {
        let pipeline = Pipeline::prepare(&cpu, &head, &raw, s, None)
            .unwrap()
            .unwrap();
        pipeline.working_pixel(0, 0, input)
    };
    let input = [0.97, 0.26, 0.18];
    let initial = sample(&settings, input);
    settings.contrast = 45.;
    let toned = sample(&settings, input);
    assert!((luma(WIDE.to_linear_srgb(toned)) - luma(WIDE.to_linear_srgb(initial))).abs() > 0.001);
    settings.saturation = 90.;
    let saturated = sample(&settings, input);
    assert!(saturated[0] > 1. && saturated[1] < 0., "{saturated:?}");
    assert!(saturated[0] - saturated[1] > toned[0] - toned[1]);
    assert!((luma(WIDE.to_linear_srgb(saturated)) - luma(WIDE.to_linear_srgb(toned))).abs() < 2e-6);
    assert!(compress_output(saturated).unwrap().compressed);
    settings.vibrance = 50.;
    settings.exposure = 2.;
    let bright = sample(&settings, [0.4; 3]);
    assert!(bright[0] > 1.5);
    close(bright, [bright[1]; 3]);
}

#[test]
fn trial_is_opt_in_and_counts_before_quantization() {
    let (cpu, raw, head, mut settings) = fixture();
    let render = |s: &DevelopSettings, space| {
        render_working(&cpu, &head, &raw, s, space, None)
            .unwrap()
            .unwrap()
    };
    let reference = render(&settings, WorkingSpace::LinearSrgb);
    let trial = render(&settings, WIDE);
    assert!(trial.diagnostics.unwrap().compressed > 0);
    assert_ne!(reference.image.rgba, trial.image.rgba);
    assert_eq!(reference.image.rgba[..4], trial.image.rgba[..4]);
    for version in [ProcessVersion::V1, ProcessVersion::V2] {
        settings = DevelopSettings {
            process_version: version,
            highlights: -25.,
            ..Default::default()
        };
        let normal = cpu.render_working(&head, &raw, &settings, None).unwrap();
        let baseline = render(&settings, WorkingSpace::LinearSrgb);
        assert!(baseline.diagnostics.is_none());
        assert_eq!(normal.rgba, baseline.image.rgba);
        let experimental = render(&settings, WIDE);
        assert_eq!(experimental.image.rgba.len(), normal.rgba.len());
        assert!(experimental.image.rgba.chunks_exact(4).all(|p| p[3] == 255));
    }
}

#[test]
fn rejects_unsupported_edits_and_honors_cancellation() {
    let (cpu, raw, head, mut settings) = fixture();
    assert!(render_working(
        &cpu,
        &head,
        &raw,
        &settings,
        WIDE,
        Some(&AtomicBool::new(true))
    )
    .unwrap()
    .is_none());
    settings.color_grade.global.sat = 25.;
    assert!(render_working(&cpu, &head, &raw, &settings, WIDE, None).is_err());
    settings.color_grade = Default::default();
    settings
        .masks
        .push(Mask::from_geometry(crate::develop::MaskGeometry::Linear {
            start: [0., 0.],
            end: [1., 0.],
        }));
    assert!(render_working(&cpu, &head, &raw, &settings, WIDE, None).is_err());
}

#[test]
fn rejects_unavailable_profiles_and_unimplemented_passes() {
    let (cpu, raw, head, mut settings) = fixture();
    plain_v2(&mut settings);
    let check = |s: &DevelopSettings, space| render_working(&cpu, &head, &raw, s, space, None);
    settings.profile = Profile::Dcp(crate::dcp::ProfileId::from_sha256([1; 32]));
    assert!(check(&settings, WIDE).is_err());
    assert!(check(&settings, WorkingSpace::LinearSrgb).is_err());
    settings.profile = Profile::Camera;
    settings.float_sharpen = true;
    assert!(check(&settings, WIDE).is_err());
    settings.float_sharpen = false;
    settings.spatial_dehaze = true;
    assert!(check(&settings, WIDE).is_err());
    settings.spatial_dehaze = false;
    let expected = check(&settings, WIDE).unwrap().unwrap().image;
    settings.ai_denoise.enabled = true;
    assert!(check(&settings, WIDE).is_err());
    settings.ai_denoise.amount = 0.;
    assert_eq!(
        check(&settings, WIDE).unwrap().unwrap().image.rgba,
        expected.rgba
    );
}

#[test]
fn changed_reconstruction_rebuilds_the_head_before_applying_adaptive_tone() {
    let (cpu, raw, head, mut settings) = fixture();
    plain_v2(&mut settings);
    settings.edge_demosaic = true;
    settings.adaptive_tone = true;
    settings.highlights = -80.;
    let params = RenderParams {
        downsample: 4,
        region: None,
    };
    let edge = cpu
        .working_image_for_settings(&raw, &params, &settings, None)
        .unwrap();
    assert!(Pipeline::prepare(&cpu, &head, &raw, &settings, None).is_err());
    let render = |h| {
        render_working(&cpu, h, &raw, &settings, WIDE, None)
            .unwrap()
            .unwrap()
            .image
            .rgba
    };
    assert_eq!(render(&head), render(&edge));
}
