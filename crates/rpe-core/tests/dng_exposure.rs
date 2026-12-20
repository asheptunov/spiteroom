//! Exercise rawler and the render boundary with a tiny uncompressed RGGB DNG.

use rawler::formats::tiff::{SRational, TiffWriter, Value};
use rawler::tags::{DngTag, TiffCommonTag as Tag};
use rpe_core::{
    decode, raw::dng_baseline_exposure, CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion,
    Profile, RenderParams, Renderer,
};

fn mosaic(baseline: Option<(i32, i32)>) -> DecodedRaw {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosaic.dng");
    let samples = (0..32 * 16).map(|i| i * 64).collect::<Vec<u16>>();
    let mut writer = TiffWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
    let offset = writer.write_data_u16_le(&samples).unwrap();
    let mut root = writer.new_directory();
    root.add_tag(DngTag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
    root.add_tag(Tag::ImageWidth, 32u32);
    root.add_tag(Tag::ImageLength, 16u32);
    root.add_tag(Tag::BitsPerSample, 16u16);
    root.add_tag(Tag::SamplesPerPixel, 1u16);
    root.add_tag(Tag::PhotometricInt, 32803u16);
    root.add_tag(Tag::CFARepeatPatternDim, Value::Short(vec![2, 2]));
    root.add_tag(Tag::CFAPattern, Value::Byte(vec![0, 1, 1, 2]));
    root.add_tag(Tag::Compression, 1u16);
    root.add_tag(Tag::StripOffsets, offset);
    root.add_tag(Tag::StripByteCounts, samples.len() as u32 * 2);
    root.add_tag(Tag::RowsPerStrip, 16u32);
    root.add_tag(
        DngTag::ColorMatrix1,
        Value::SRational(
            [1, 0, 0, 0, 1, 0, 0, 0, 1]
                .map(|n| SRational::new(n, 1))
                .into(),
        ),
    );
    let rational = |n, d| Value::SRational(vec![SRational::new(n, d)]);
    root.add_tag(DngTag::BaselineExposureOffset, rational(2, 1));
    if let Some((n, d)) = baseline {
        root.add_tag(DngTag::BaselineExposure, rational(n, d));
    }
    writer.build(root).unwrap();

    let raw = decode(&path).unwrap();
    assert_eq!(raw.dng_baseline_ev, dng_baseline_exposure(&path).unwrap());
    assert_eq!(raw.samples, samples, "decoder changed sensor values");
    raw
}

#[test]
fn only_file_baseline_is_added_to_the_resolved_profile_and_slider() {
    let mut settings = DevelopSettings {
        exposure: 0.25,
        ..Default::default()
    };
    for (tag, ev) in [
        (Some((3, 4)), 0.75),
        (Some((-1, 2)), -0.5),
        (Some((0, 1)), 0.0),
        (Some((1, 0)), 0.0),
        (None, 0.0),
    ] {
        let raw = mosaic(tag);
        for (profile, profile_ev) in [(Profile::Camera, 0.5), (Profile::Monochrome, 0.75)] {
            settings.profile = profile;
            assert_eq!(
                raw.v2_exposure_gain(&settings, profile_ev),
                2.0f32.powf(profile_ev + 0.25 + ev)
            );
        }
        settings.profile = Profile::Linear;
        assert_eq!(raw.v2_exposure_gain(&settings, 0.0), 2.0f32.powf(0.25));
        assert_eq!(settings.exposure, 0.25);
    }
}

#[test]
fn invalid_gain_falls_back_to_the_profile() {
    let settings = DevelopSettings::default();
    for n in [i32::MAX, i32::MIN] {
        assert_eq!(mosaic(Some((n, 1))).v2_exposure_gain(&settings, 1.0), 2.0);
    }
}

#[test]
fn legacy_render_ignores_baseline_in_preview_and_full_resolution() {
    let renderer = CpuRenderer::default();
    let plain = mosaic(None);
    let tagged = mosaic(Some((2, 1)));
    assert_eq!(tagged.dng_baseline_ev, Some(2.0));
    let settings = DevelopSettings {
        process_version: ProcessVersion::V1,
        ..Default::default()
    };
    for params in [
        RenderParams::full(),
        RenderParams {
            downsample: 2,
            ..Default::default()
        },
    ] {
        let render = |raw, edit| renderer.render(raw, edit, &params).unwrap().image;
        let reference = render(&plain, &settings);
        assert_eq!(reference, render(&tagged, &settings));
        let brighter = DevelopSettings {
            exposure: 2.0,
            ..settings.clone()
        };
        assert_ne!(reference, render(&plain, &brighter));
        let mut upgraded = settings.clone();
        assert!(upgraded.upgrade_process());
        let corrected = render(&tagged, &upgraded);
        assert_ne!(render(&plain, &upgraded), corrected);
        let mut manual = upgraded.clone();
        manual.exposure = 2.;
        assert_eq!(render(&plain, &manual), corrected);
        assert_eq!(upgraded.exposure, 0.);
        let head = renderer.working_image(&tagged, &params, None).unwrap();
        assert_eq!(
            renderer
                .render_working(&head, &tagged, &upgraded, None)
                .unwrap(),
            corrected
        );
    }
}
