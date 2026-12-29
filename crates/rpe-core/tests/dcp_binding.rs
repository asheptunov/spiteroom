//! Edit and rendering boundaries for explicit V2 camera profiles.
use rpe_core::{
    calibration::{MonotoneSpline, BASE_CURVE_XS},
    color::{srgb_gamma, WorkingSpace},
    dcp::{Calibration, CameraInput, CameraProfile, CameraWhite, ProfileId, ResolvedProfile},
    metadata::IDENTITY_COLOR_MATRIX,
    CoreError, CpuRenderer, DecodedRaw, DevelopSettings, Mask, MaskGeometry, ProcessVersion,
    Profile, RenderParams, Renderer, WhiteBalance,
};

fn edit() -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        // V2.1 replaces the display curve that these tests describe.
        v2_minor: rpe_core::V2Minor::V2_0,
        profile: Profile::Dcp(id()),
        ..Default::default()
    }
}

fn id() -> ProfileId {
    ProfileId::from_sha256([0xab; 32])
}

fn raw() -> DecodedRaw {
    DecodedRaw {
        metadata: serde_json::from_value(serde_json::json!({
            "make":"Test","model":"Camera","orientation":"Normal","width":32,"height":16,
            "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4096,
            "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
        }))
        .unwrap(),
        width: 32,
        height: 16,
        samples: vec![512; 512],
        dng_baseline_ev: Some(1.),
        as_shot_estimate: Default::default(),
    }
}

fn renderer(raw: &DecodedRaw) -> CpuRenderer {
    renderer_with_curve(raw, None)
}

fn renderer_with_curve(raw: &DecodedRaw, tone_curve: Option<Vec<[f32; 2]>>) -> CpuRenderer {
    let p = CameraProfile {
        unique_camera_model: "Test Camera".into(),
        name: "Synthetic".into(),
        copyright: None,
        calibration_signature: None,
        embed_policy: None,
        primary: Calibration {
            illuminant: 21,
            color_matrix: IDENTITY_COLOR_MATRIX,
            forward_matrix: Some(WorkingSpace::LinearProPhoto.to_xyz_matrix()),
            hue_sat_map: None,
        },
        secondary: None,
        baseline_exposure_offset: Some(-0.5),
        look_table: None,
        tone_curve,
    };
    let mut input = CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1.; 3]));
    input.baseline_exposure = Some(1.);
    let dcp = ResolvedProfile::new(id(), p, input, raw).unwrap();
    assert_eq!(dcp.id(), id());
    assert_eq!(dcp.name(), "Synthetic");
    CpuRenderer {
        dcp: Some(dcp.into()),
        ..Default::default()
    }
}

#[test]
fn linear_highlight_handling_never_changes_a_local_camera_profile() {
    let mut raw = raw();
    for row in raw.samples.chunks_exact_mut(raw.width).step_by(2) {
        for sample in row.iter_mut().step_by(2) {
            *sample = 3500;
        }
    }
    let cpu = renderer(&raw);
    for dcp_camera_tone in [false, true] {
        let mut s = DevelopSettings {
            exposure: 1.,
            dcp_camera_tone,
            ..edit()
        };
        let render =
            |s: &DevelopSettings| cpu.render(&raw, s, &RenderParams::full()).unwrap().image;
        let expected = render(&s);
        s.smooth_linear_highlights = true;
        assert_eq!(render(&s), expected);
    }
}

#[test]
fn camera_tone_round_trips_with_the_profile_and_defaults_off() {
    let mut settings = edit();
    let old = settings.to_json().unwrap();
    assert!(!old.contains("dcp_camera_tone"));
    assert!(!old.contains("dcp_preserve_hue"));
    assert!(!DevelopSettings::from_json(&old).unwrap().dcp_preserve_hue);
    assert!(!old.contains("dcp_camera_boundary"));
    assert!(
        !DevelopSettings::from_json(&old)
            .unwrap()
            .dcp_camera_boundary
    );
    assert!(!old.contains("dcp_highlights"));
    assert!(!DevelopSettings::from_json(&old).unwrap().dcp_highlights);
    assert!(!DevelopSettings::from_json(&old).unwrap().dcp_camera_tone);
    settings.dcp_camera_tone = true;
    settings.dcp_preserve_hue = true;
    assert_eq!(
        DevelopSettings::from_json(&settings.to_json().unwrap()).unwrap(),
        settings
    );
    settings.set_profile(Profile::Dcp(id()));
    assert!(settings.dcp_preserve_hue);
    assert!(settings.dcp_camera_tone);
    assert!(!settings.dcp_highlights);
    settings.set_profile(Profile::Camera);
    assert!(!settings.dcp_preserve_hue);
    assert!(!settings.dcp_camera_tone);
    settings.set_profile(Profile::Dcp(id()));
    assert!(settings.dcp_highlights);
    assert!(settings.dcp_camera_boundary);
    assert_eq!(
        DevelopSettings::from_json(&settings.to_json().unwrap()).unwrap(),
        settings
    );
    settings.dcp_camera_tone = true;
    settings.dcp_preserve_hue = true;
    settings.reset();
    assert!(!settings.dcp_camera_boundary);
    assert!(!settings.dcp_preserve_hue);
    assert!(!settings.dcp_highlights);
    assert!(!settings.dcp_camera_tone);
    assert_eq!(settings.process_version, ProcessVersion::V2);
}

#[test]
fn camera_tone_uses_just_exposure_then_display_curve() {
    let mut raw = raw();
    // Leave a neutral patch at the left, add a colored patch to catch
    // accidental application of Camera default chroma or matrix terms.
    for row in raw.samples.chunks_exact_mut(raw.width).step_by(2) {
        for sample in row[16..].iter_mut().step_by(2) {
            *sample = 760;
        }
    }
    let mut cpu = renderer(&raw);
    let params = RenderParams::full();
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let mut s = edit();
    s.exposure = -0.25;
    // Isolate the display transform from spatial processing on this tiny chart.
    s.color_nr = 0.;
    s.sharpen.amount = 0.;
    let old = cpu.render(&raw, &s, &params).unwrap().image;
    cpu.calibration.base_exposure_ev = 0.75;
    cpu.calibration.base_curve = [0., 0.04, 0.14, 0.26, 0.43, 0.72, 0.92, 1.];
    assert_eq!(cpu.render(&raw, &s, &params).unwrap().image, old);
    s.dcp_camera_tone = true;
    let full = cpu.render(&raw, &s, &params).unwrap().image;
    assert_ne!(old, full);
    // Neutral sensor patch at 1/8, with +1 file, -0.5 profile, +0.75
    // camera and -0.25 user stops. The display curve follows gamma.
    let curve = MonotoneSpline::new(&BASE_CURVE_XS, &cpu.calibration.base_curve);
    let expected = (255. * curve.eval(srgb_gamma(0.25))).round() as u8;
    assert_eq!(&full.rgba[..4], &[expected, expected, expected, 255]);
    assert_ne!(full.rgba[4 * 24], full.rgba[4 * 24 + 1]);
    cpu.calibration.wb_trim = [2., 0.5];
    cpu.calibration.look_matrix = [[0.; 3]; 3];
    cpu.calibration.base_chroma = 0.;
    cpu.calibration.chroma_by_luma = [0.; 4];
    cpu.calibration.exposure_shoulder = [0., 4.];
    assert_eq!(
        cpu.render_working_checked(&head, &raw, &s, None)
            .unwrap()
            .unwrap(),
        full
    );
}

#[test]
fn an_embedded_curve_or_builtin_profile_always_ignores_camera_tone() {
    let raw = raw();
    let params = RenderParams::full();
    for curve in [
        vec![[0., 0.], [1., 1.]],
        vec![[0., 0.], [0.5, 0.7], [1., 1.]],
    ] {
        let cpu = renderer_with_curve(&raw, Some(curve));
        let mut s = edit();
        s.exposure = 3.;
        let before = cpu.render(&raw, &s, &params).unwrap().image;
        s.dcp_camera_tone = true;
        s.dcp_preserve_hue = true;
        s.dcp_highlights = true;
        assert_eq!(cpu.render(&raw, &s, &params).unwrap().image, before);
    }
    let cpu = renderer(&raw);
    for process_version in [ProcessVersion::V1, ProcessVersion::V2] {
        for profile in Profile::ALL {
            let mut s = DevelopSettings {
                profile,
                process_version,
                ..Default::default()
            };
            let before = cpu.render(&raw, &s, &params).unwrap().image;
            s.dcp_camera_tone = true;
            s.dcp_preserve_hue = true;
            assert_eq!(cpu.render(&raw, &s, &params).unwrap().image, before);
        }
    }
}

#[test]
fn only_canonical_ids_in_v2_edits() {
    let mut settings = edit();
    let json = settings.to_json().unwrap();
    assert_eq!(DevelopSettings::from_json(&json).unwrap(), settings);
    assert_eq!(
        settings.profile.to_string(),
        format!("dcp:{}", "ab".repeat(32))
    );
    let mut v = serde_json::from_str::<serde_json::Value>(&json).unwrap();
    assert_eq!(v["profile"], serde_json::json!({"dcp":"ab".repeat(32)}));
    for bad in [
        "../profile".to_string(),
        r"C:\temp\bad.dcp".into(),
        "A".repeat(64),
        "x".repeat(64),
        "0".repeat(63),
        "a".repeat(65),
        "ö".repeat(32),
    ] {
        v["profile"]["dcp"] = serde_json::json!(bad);
        assert!(DevelopSettings::from_json(&v.to_string()).is_err());
    }
    assert!(DevelopSettings::from_json(&json.replace("v2", "v1")).is_err());
    settings.process_version = ProcessVersion::V1;
    assert!(settings.to_json().is_err());
    settings.reset();
    assert_eq!(settings.profile, Profile::Camera);
}

fn rejected(cpu: &CpuRenderer, raw: &DecodedRaw, edits: &DevelopSettings) {
    let params = RenderParams::full();
    let head = cpu.working_image(raw, &params, None).unwrap();
    assert!(matches!(
        cpu.render(raw, edits, &params),
        Err(CoreError::Profile(_))
    ));
    assert!(cpu.render_working_checked(&head, raw, edits, None).is_err());
    assert!(cpu.render_working(&head, raw, edits, None).is_none());
    assert!(cpu.render_sharpen_mask(&head, raw, edits, None).is_none());
    let mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.; 2],
        end: [1.; 2],
    });
    assert!(cpu
        .render_mask_coverage(&head, raw, edits, &mask, None)
        .is_none());
    assert!(rpe_core::render::render_luma_working(cpu, &head, raw, edits).is_err());
}

#[test]
fn stale_wrong_and_unresolved_bindings_never_revert_to_a_builtin() {
    let mut raw = raw();
    let cpu = renderer(&raw);
    rejected(&CpuRenderer::default(), &raw, &edit());
    let mut wrong = edit();
    wrong.profile = Profile::Dcp(ProfileId::from_sha256([0; 32]));
    rejected(&cpu, &raw, &wrong);
    let mut v1 = edit();
    v1.process_version = ProcessVersion::V1;
    rejected(&cpu, &raw, &v1);
    raw.dng_baseline_ev = None;
    rejected(&cpu, &raw, &edit());
    raw.dng_baseline_ev = Some(1.);
    raw.metadata.model = "Different".into();
    rejected(&cpu, &raw, &edit());
    raw.metadata.model = "Camera".into();
    raw.metadata.wb_coeffs[2] = 2.;
    rejected(&cpu, &raw, &edit());
}

#[test]
fn precision_sharpening_uses_the_bound_profile_for_pixels_and_overlay() {
    let mut raw = raw();
    for (i, pixel) in raw.samples.iter_mut().enumerate() {
        *pixel = if i % raw.width < 16 { 120 } else { 680 };
    }
    let cpu = renderer(&raw);
    let mut s = edit();
    s.float_sharpen = true;
    s.sharpen.amount = 90.;
    s.sharpen.masking = 50.;
    s.color_nr = 60.;
    s.color_smoothness = 85.;
    let mut mask = Mask::from_geometry(MaskGeometry::raster_from_coverage(2, 2, &[0., 1., 0., 1.]));
    mask.adjustments.sharpness = 45.;
    s.masks.push(mask);
    let p = RenderParams::full();
    let head = cpu.working_image(&raw, &p, None).unwrap();
    let expected = cpu.render(&raw, &s, &p).unwrap().image;
    assert_eq!(cpu.render_working(&head, &raw, &s, None).unwrap(), expected);
    let overlay = cpu.render_sharpen_mask(&head, &raw, &s, None).unwrap();
    assert!(overlay.rgba.chunks_exact(4).any(|px| px[0] > 0));
    let missing = CpuRenderer::default();
    assert!(missing.render_sharpen_mask(&head, &raw, &s, None).is_none());
    assert!(missing.render(&raw, &s, &p).is_err());
}

#[test]
fn camera_tone_and_precision_overlay_follow_a_reconstruction_switch() {
    let mut raw = raw();
    for (i, pixel) in raw.samples.iter_mut().enumerate() {
        let (x, y) = (i % raw.width, i / raw.width);
        *pixel = (360 + ((x * 3 + y * 7 + x * y) % 17) * 64) as u16;
    }
    let cpu = renderer(&raw);
    let mut settings = edit();
    settings.dcp_camera_tone = true;
    settings.float_sharpen = true;
    settings.sharpen.amount = 75.;
    settings.sharpen.masking = 35.;
    settings.luma_nr = 40.;
    for ds in [1, 2] {
        let params = RenderParams {
            downsample: ds,
            region: None,
        };
        settings.edge_demosaic = false;
        let cached = cpu.working_image(&raw, &params, None).unwrap();
        let previous = cpu
            .render_sharpen_mask(&cached, &raw, &settings, None)
            .unwrap();
        settings.edge_demosaic = true;
        let current = cpu
            .working_image_for_settings(&raw, &params, &settings, None)
            .unwrap();
        let mask = cpu
            .render_sharpen_mask(&current, &raw, &settings, None)
            .unwrap();
        assert!(mask != previous);
        assert!(
            cpu.render_sharpen_mask(&cached, &raw, &settings, None)
                .unwrap()
                == mask
        );
        let photo = cpu.render(&raw, &settings, &params).unwrap().image;
        assert!(cpu.render_working(&cached, &raw, &settings, None).unwrap() == photo);
    }
}

#[test]
fn adaptive_recovery_with_profile_matches_mask_zoom_and_export() {
    let raw = raw();
    let cpu = renderer(&raw);
    for exposure in [-1., 2., 4.] {
        let mut s = edit();
        s.adaptive_tone = true;
        s.highlights = -100.;
        s.shadows = 50.;
        s.exposure = exposure;
        let mut mask = Mask::from_geometry(MaskGeometry::raster_from_coverage(2, 2, &[1.; 4]));
        mask.adjustments.highlights = s.highlights;
        mask.adjustments.shadows = s.shadows;
        let masked = DevelopSettings {
            highlights: 0.,
            shadows: 0.,
            masks: vec![mask],
            ..s.clone()
        };
        for ds in [1, 2, 4] {
            let p = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu.working_image(&raw, &p, None).unwrap();
            let expected = cpu.render(&raw, &s, &p).unwrap().image;
            assert_eq!(
                cpu.render_working_checked(&head, &raw, &masked, None)
                    .unwrap()
                    .unwrap(),
                expected
            );
            let plain = DevelopSettings {
                highlights: 0.,
                shadows: 0.,
                ..s.clone()
            };
            assert_ne!(cpu.render(&raw, &plain, &p).unwrap().image, expected);
            let crop = cpu
                .render(
                    &raw,
                    &s,
                    &RenderParams {
                        downsample: ds,
                        region: Some((4, 4, 16, 8)),
                    },
                )
                .unwrap()
                .image;
            for row in 0..crop.height {
                let start = ((4 / ds + row) * expected.width + 4 / ds) * 4;
                let n = crop.width * 4;
                assert_eq!(
                    &expected.rgba[start..start + n],
                    &crop.rgba[row * n..(row + 1) * n]
                );
            }
        }
    }
}

#[test]
fn full_and_cached_paths_apply_file_profile_and_user_exposure_once() {
    let raw = raw();
    let cpu = renderer(&raw);
    let params = RenderParams::full();
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let mut settings = edit();
    for ev in [0., 0.5, -1.] {
        settings.exposure = ev;
        let full = cpu.render(&raw, &settings, &params).unwrap().image;
        assert_eq!(
            cpu.render_working_checked(&head, &raw, &settings, None)
                .unwrap()
                .unwrap(),
            full
        );
        let expected = (255. * srgb_gamma(0.125 * (0.5 + ev).exp2())).round() as u8;
        assert_eq!(&full.rgba[..4], &[expected, expected, expected, 255]);
    }
    settings.white_balance = WhiteBalance::Custom {
        temperature: 3000.,
        tint: 20.,
    };
    let image = cpu.render(&raw, &settings, &params).unwrap().image;
    assert_ne!(image.rgba[0], image.rgba[2]);
    for process in [ProcessVersion::V1, ProcessVersion::V2] {
        for profile in Profile::ALL {
            let builtin = DevelopSettings {
                profile,
                process_version: process,
                ..Default::default()
            };
            assert_eq!(
                cpu.render(&raw, &builtin, &params).unwrap().image,
                CpuRenderer::default()
                    .render(&raw, &builtin, &params)
                    .unwrap()
                    .image
            );
        }
    }
}

#[test]
fn profiled_output_rebuilds_stale_heads_with_local_noise_and_haze() {
    let mut raw = raw();
    for (i, v) in raw.samples.iter_mut().enumerate() {
        *v = (120 + (i % raw.width) * 29 + (i * 17 % 47)) as u16;
    }
    let cpu = renderer(&raw);
    let mut mask = Mask::from_geometry(MaskGeometry::raster_from_coverage(2, 2, &[0., 1., 0., 1.]));
    mask.adjustments.dehaze = -30.;
    mask.adjustments.noise = 70.;
    mask.adjustments.sharpness = 25.;
    let mut settings = DevelopSettings {
        dcp_camera_tone: true,
        edge_demosaic: true,
        float_sharpen: true,
        spatial_dehaze: true,
        dehaze: 45.,
        adaptive_tone: true,
        highlights: -65.,
        shadows: 80.,
        luma_nr: 35.,
        masks: vec![mask],
        ..edit()
    };
    settings.sharpen.amount = 60.;
    let convert = |src: &[f32], dst: &mut [f32]| {
        for (source, target) in src.iter().zip(dst) {
            *target = source * 0.75;
        }
        Ok(())
    };
    for downsample in [1, 2] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let stale = cpu.working_image(&raw, &params, None).unwrap();
        let preview = cpu
            .render_working_with_output(&stale, &raw, &settings, Some(&convert), None)
            .unwrap()
            .unwrap();
        let export = cpu
            .render_with_output(&raw, &settings, &params, None, Some(&convert))
            .unwrap()
            .image;
        assert_eq!(preview, export);
        let original = cpu.render(&raw, &settings, &params).unwrap().image;
        assert_ne!(preview, original);
        assert_eq!(
            original,
            cpu.render_working(&stale, &raw, &settings, None).unwrap()
        );
    }
}

#[test]
fn adaptive_dehaze_uses_the_bound_profile_in_preview_and_export() {
    let mut raw = raw();
    for (i, v) in raw.samples.iter_mut().enumerate() {
        *v = 150 + (i % raw.width) as u16 * 36;
    }
    let cpu = renderer(&raw);
    let params = RenderParams::full();
    let head = cpu.working_image(&raw, &params, None).unwrap();
    for (amount, scene) in [(-55., false), (55., false), (-55., true), (55., true)] {
        let s = DevelopSettings {
            spatial_dehaze: true,
            scene_haze: scene,
            scene_dehaze: scene,
            dehaze: amount,
            ..edit()
        };
        let restored = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
        let preview = cpu.render_working(&head, &raw, &restored, None).unwrap();
        assert_eq!(preview, cpu.render(&raw, &s, &params).unwrap().image);
        assert_ne!(preview, cpu.render(&raw, &edit(), &params).unwrap().image);
        assert!(CpuRenderer::default()
            .render_working(&head, &raw, &s, None)
            .is_none());
    }
}

#[test]
fn camera_tone_preserves_vignette_headroom_and_gentle_default_shadow_toe() {
    let mut raw = raw();
    // Deep shadow strip (~0.01 linear, sRGB ~0.10) and bright highlight strip.
    for row in raw.samples.chunks_exact_mut(raw.width) {
        row[..16].fill(40);
        row[16..].fill(950);
    }
    let cpu = renderer(&raw);
    let params = RenderParams::full();
    let mut s = edit();
    s.color_nr = 0.;
    s.sharpen.amount = 0.;
    s.dcp_camera_tone = true;
    s.dcp_highlights = true;
    // Strong positive exposure (~3.4 linear on top of baseline + camera EV)
    // simulates DNG vignette corner lift that previously overshot the 1.076 asymptote.
    s.exposure = 2.5;
    let bright = cpu.render(&raw, &s, &params).unwrap().image;
    let hi_code = bright.rgba[4 * 24];
    assert!(
        hi_code > 220 && hi_code < 255,
        "highlight shoulder should preserve headroom below 255, got {hi_code}"
    );
    // At low exposure, deep shadows use the gentler DCP default shadow toe
    // rather than crushing down to Profile::Camera's steeper 0.0163 knot.
    s.exposure = -1.35;
    let shadow = cpu.render(&raw, &s, &params).unwrap().image;
    let sh_code = shadow.rgba[0];
    let mut custom = renderer(&raw);
    custom.calibration.base_curve = [0., 0.016, 0.179, 0.384, 0.591, 0.766, 0.877, 1.];
    let steep_code = custom.render(&raw, &s, &params).unwrap().image.rgba[0];
    assert!(
        sh_code > steep_code,
        "default DCP shadow toe ({sh_code}) should lift above steep toe ({steep_code})"
    );
}

#[path = "dcp_binding/levels.rs"]
mod levels;
