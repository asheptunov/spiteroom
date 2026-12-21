use rpe_core::{
    dcp::{CameraProfile, ProfileId, ResolvedProfile},
    raw::{dcp_input, probe_dcp_input},
    test_support::dcp_pair_with_neutral,
    CpuRenderer, DevelopSettings, ProcessVersion, Profile, RenderParams, Renderer, WhiteBalance,
};

#[test]
fn only_as_shot_neutral_accepts_three_positive_shorts() {
    use rawler::formats::tiff::{Rational, TiffWriter, Value};
    use rawler::tags::DngTag as Tag;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tags.dng");
    let probe = |tags: Vec<(Tag, Value)>| {
        let writer = TiffWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut root = writer.new_directory();
        root.add_tag(Tag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
        root.add_tag(Tag::UniqueCameraModel, "Test Camera");
        for (tag, value) in tags {
            root.add_tag(tag, value);
        }
        writer.build(root).unwrap();
        probe_dcp_input(&path, 0)
    };
    for malformed in [
        Value::Short(vec![1, 2]),
        Value::Short(vec![1, 2, 3, 4]),
        Value::Short(vec![2, 0, 1]),
        Value::Long(vec![1, 2, 3]),
        Value::Rational(vec![Rational::new(1, 0); 3]),
    ] {
        assert!(probe(vec![(Tag::AsShotNeutral, malformed)]).is_err());
    }
    let neutral = || (Tag::AsShotNeutral, Value::Short(vec![65535, 55000, 45000]));
    let short_xy = (Tag::AsShotWhiteXY, Value::Short(vec![1, 1]));
    assert!(probe(vec![short_xy]).is_err());
    let xy = (
        Tag::AsShotWhiteXY,
        Value::Rational(vec![Rational::new(1, 3); 2]),
    );
    assert!(probe(vec![neutral(), xy]).is_err());
    assert!(probe(vec![
        neutral(),
        (Tag::AnalogBalance, Value::Short(vec![1; 3]))
    ])
    .is_err());
    assert!(probe(vec![neutral()]).is_ok());
}

fn loaded(neutral: [u16; 3], denominator: Option<u16>) -> (CpuRenderer, rpe_core::DecodedRaw) {
    let dir = tempfile::tempdir().unwrap();
    let (dng, profile) = dcp_pair_with_neutral(neutral, denominator);
    let path = dir.path().join("camera.dng");
    std::fs::write(&path, dng).unwrap();
    let raw = rpe_core::decode(&path).unwrap();
    let metadata = rpe_core::probe(&path).unwrap();
    assert_eq!(raw.metadata.wb_coeffs, metadata.wb_coeffs);
    let p = CameraProfile::parse(&profile).unwrap();
    let probed = probe_dcp_input(&path, 0).unwrap();
    let input = dcp_input(&path, &raw.metadata).unwrap();
    let peak = f32::from(*neutral.iter().max().unwrap());
    let expected_gains = denominator
        .is_none()
        .then(|| neutral.map(|n| (f32::from(n) / peak).recip()));
    for white in [&probed, &input] {
        assert_eq!(white.short_neutral_gains(), expected_gains);
        assert_eq!(
            p.transform(white).unwrap().neutral,
            neutral.map(|n| f32::from(n) / peak)
        );
    }
    let id = ProfileId::from_sha256([0x29; 32]);
    let profile = ResolvedProfile::new(id, p, input, &raw).unwrap();
    assert_eq!(profile.short_neutral_gains(), expected_gains);
    assert_eq!(raw.short_neutral_gains(), expected_gains);
    let cpu = CpuRenderer {
        dcp: Some(profile.into()),
        ..Default::default()
    };
    (cpu, raw)
}

fn edit(cpu: &CpuRenderer) -> DevelopSettings {
    let mut settings = DevelopSettings {
        process_version: ProcessVersion::V2,
        profile: Profile::Dcp(cpu.dcp.as_ref().unwrap().id()),
        highlights: -70.,
        shadows: 80.,
        ..Default::default()
    };
    settings.set_adaptive_tone(true);
    settings
}

const CUSTOM: WhiteBalance = WhiteBalance::Custom {
    temperature: 5400.,
    tint: 8.,
};

#[test]
fn short_matches_scaled_rational_in_full_preview_and_masked_native_regions() {
    use rpe_core::{Mask, MaskGeometry};
    // Include values with rawler reciprocals below the CCT estimator floor
    // and a peak outside green to catch green-only normalization.
    for neutral in [[3000, 4096, 3500], [65535, 48000, 57400]] {
        let (cpu, raw) = loaded(neutral, None);
        let (reference, other) = loaded(neutral, neutral.iter().copied().max());
        assert_eq!(raw.samples, other.samples);
        for wb in [WhiteBalance::AsShot, CUSTOM] {
            let mut s = edit(&cpu);
            s.white_balance = wb;
            let mut ordinary = s.clone();
            ordinary.set_adaptive_tone(false);
            let mut masked = s.clone();
            let mut m =
                Mask::from_geometry(MaskGeometry::raster_from_coverage(2, 2, &[0., 1., 0., 1.]));
            m.adjustments.highlights = s.highlights;
            m.adjustments.shadows = s.shadows;
            masked.highlights = 0.;
            masked.shadows = 0.;
            masked.masks.push(m);
            for params in [
                RenderParams::full(),
                RenderParams::for_max_dim(&raw, 16),
                RenderParams::for_region(5, 3, 18, 11),
            ] {
                for settings in [&ordinary, &s, &masked] {
                    let actual = cpu.render(&raw, settings, &params).unwrap().image;
                    let expected = reference.render(&other, settings, &params).unwrap().image;
                    assert!(actual.rgba.chunks_exact(4).any(|px| px[1] > 30));
                    assert!(actual == expected, "{neutral:?} {params:?} {wb:?}");
                }
            }
        }
    }
}

#[test]
fn profile_switches_keep_separate_scene_measurements_and_saved_camera_edits() {
    // A small scale keeps the original built-in image visible. A RATIONAL
    // denominator of one reproduces the rawler gains before SHORT support.
    let neutral = [3, 4, 2];
    let (cpu, raw) = loaded(neutral, None);
    let (_, legacy) = loaded(neutral, Some(1));
    assert_eq!(raw.metadata.wb_coeffs, legacy.metadata.wb_coeffs);
    let builtin = CpuRenderer::default();
    let full = RenderParams::full();
    let mut s = edit(&cpu);
    s.white_balance = CUSTOM;
    let mut camera = s.clone();
    camera.set_profile(Profile::Camera);
    let v1 = DevelopSettings {
        process_version: ProcessVersion::V1,
        profile: Profile::Camera,
        white_balance: CUSTOM,
        ..Default::default()
    };
    for settings in [&v1, &camera] {
        let saved = DevelopSettings::from_json(&settings.to_json().unwrap()).unwrap();
        let original = builtin.render(&legacy, &saved, &full).unwrap().image;
        assert!(cpu.render(&raw, &saved, &full).unwrap().image == original);
    }
    let expected_profile = cpu.render(&raw, &s, &full).unwrap().image;
    let expected_camera = builtin.render(&legacy, &camera, &full).unwrap().image;
    assert!(expected_camera != expected_profile);
    for first_camera in [true, false] {
        let head = cpu
            .working_image_for_settings(&raw, &full, &s, None)
            .unwrap();
        for use_camera in [first_camera, !first_camera, first_camera] {
            let (settings, expected) = if use_camera {
                (&camera, &expected_camera)
            } else {
                (&s, &expected_profile)
            };
            assert!(head.matches_demosaic(&raw, settings));
            assert!(&cpu.render_working(&head, &raw, settings, None).unwrap() == expected);
        }
    }
}

#[test]
fn builtin_upgrade_matches_unit_scale_for_as_shot_and_custom() {
    for neutral in [[3000, 4096, 3500], [65535, 48000, 57400]] {
        let (cpu, raw) = loaded(neutral, None);
        let (_, reference) = loaded(neutral, neutral.iter().copied().max());
        let label = reference.as_shot_temp_tint();
        let (temperature, tint) = cpu.calibration.as_shot_wb_label(label.0, label.1);
        for profile in [Profile::Camera, Profile::Linear, Profile::Monochrome] {
            let mut s = DevelopSettings::default();
            assert!(s.upgrade_process());
            s.set_profile(profile);
            let restored = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
            for params in [RenderParams::full(), RenderParams::for_max_dim(&raw, 16)] {
                let image = |input: &rpe_core::DecodedRaw, edit: &DevelopSettings| {
                    cpu.render(input, edit, &params).unwrap().image
                };
                let expected = image(&reference, &restored);
                assert!(expected.rgba.chunks_exact(4).any(|px| px[1] > 30));
                assert_eq!(image(&raw, &restored), expected);
                let mut custom = restored.clone();
                custom.white_balance = WhiteBalance::Custom { temperature, tint };
                assert_eq!(image(&raw, &custom), expected);
                custom.white_balance = CUSTOM;
                assert_eq!(image(&raw, &custom), image(&reference, &custom));
            }
        }
    }
}

#[test]
fn short_neutral_upgrade_and_undo_reuse_a_masked_native_head_without_stale_analysis() {
    use rpe_core::{develop::Crop, render::viewport, Mask, MaskGeometry};
    let neutral = [3, 4, 2];
    let (cpu, raw) = loaded(neutral, None);
    let (_, unit) = loaded(neutral, Some(4));
    let (_, original) = loaded(neutral, Some(1));
    let mut current = DevelopSettings::default();
    current.upgrade_process();
    current.set_adaptive_tone(true);
    current.highlights = -70.;
    current.shadows = 80.;
    current.crop = Some(Crop {
        x: 0.125,
        y: 0.125,
        width: 0.75,
        height: 0.75,
        angle: 0.,
    });
    let mut mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.; 2],
        end: [1.; 2],
    });
    mask.components[0].anchor = current.crop;
    mask.adjustments.highlights = -20.;
    mask.adjustments.shadows = 25.;
    current.masks.push(mask);

    let mut saved = current.clone();
    saved.normalize_short_neutral = false;
    let old = saved.to_json().unwrap();
    assert!(!old.contains("normalize_short_neutral"));
    let mut saved = DevelopSettings::from_json(&old).unwrap();
    assert!(!saved.upgrade_process());
    assert_eq!(saved.to_json().unwrap(), old);
    let window = (3, 2, 15, 7);
    let params = viewport::params(&raw, &current, window).unwrap();
    let render = |head: &rpe_core::render::WorkingImage,
                  raw: &rpe_core::DecodedRaw,
                  settings: &DevelopSettings| {
        viewport::render_checked(&cpu, head, raw, settings, window, None)
            .unwrap()
            .unwrap()
    };
    let fresh = |input: &rpe_core::DecodedRaw, settings: &DevelopSettings| {
        let head = cpu
            .working_image_for_settings(input, &params, settings, None)
            .unwrap();
        render(&head, input, settings)
    };
    let corrected = fresh(&unit, &current);
    let legacy = fresh(&original, &saved);
    assert_ne!(corrected, legacy);
    for first in [&current, &saved] {
        let head = cpu
            .working_image_for_settings(&raw, &params, first, None)
            .unwrap();
        for s in [first, &saved, &current, &saved] {
            let expected = if s.normalize_short_neutral {
                &corrected
            } else {
                &legacy
            };
            assert_eq!(&render(&head, &raw, s), expected);
        }
    }
    // A local profile has always normalized this neutral regardless of the flag.
    for s in [&mut current, &mut saved] {
        s.set_profile(Profile::Dcp(cpu.dcp.as_ref().unwrap().id()));
    }
    assert_eq!(fresh(&raw, &current), fresh(&raw, &saved));
}
