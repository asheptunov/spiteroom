//! A generated, neutral DNG and a linear RGB ICC profile make the difference
//! between conversion and mere JPEG tagging independently measurable.
use assert_cmd::Command;
use image::{codecs::jpeg::JpegDecoder, ImageDecoder};
use moxcms::{ColorProfile, LocalizableString, ProfileText, ToneReprCurve};
use predicates::str::contains;
use rawler::formats::tiff::{Rational, SRational, TiffWriter, Value};
use rawler::tags::{DngTag, TiffCommonTag as Tag};
use rpe_catalog::{Catalog, NewAsset};
use rpe_core::{DevelopSettings, Profile};
use std::io::Cursor;
use std::path::Path;

fn render(root: &Path) -> Command {
    let mut cmd = Command::cargo_bin("rpe").unwrap();
    cmd.arg("--catalog")
        .arg(root.join("test.rpedb"))
        .args(["render", "1"]);
    cmd
}

fn asset(root: &Path) {
    let path = root.join("neutral.dng");
    let samples = vec![13107; 64 * 32]; // linear 0.2
    let mut writer = TiffWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
    let offset = writer.write_data_u16_le(&samples).unwrap();
    let mut ifd = writer.new_directory();
    ifd.add_tag(DngTag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
    ifd.add_tag(Tag::ImageWidth, 64u32);
    ifd.add_tag(Tag::ImageLength, 32u32);
    ifd.add_tag(Tag::BitsPerSample, 16u16);
    ifd.add_tag(Tag::SamplesPerPixel, 1u16);
    ifd.add_tag(Tag::PhotometricInt, 32803u16);
    ifd.add_tag(Tag::CFARepeatPatternDim, Value::Short(vec![2, 2]));
    ifd.add_tag(Tag::CFAPattern, Value::Byte(vec![0, 1, 1, 2]));
    ifd.add_tag(Tag::Compression, 1u16);
    ifd.add_tag(Tag::StripOffsets, offset);
    ifd.add_tag(Tag::StripByteCounts, samples.len() as u32 * 2);
    ifd.add_tag(Tag::RowsPerStrip, 32u32);
    ifd.add_tag(
        DngTag::ColorMatrix1,
        Value::SRational(
            [1, 0, 0, 0, 1, 0, 0, 0, 1]
                .map(|n| SRational::new(n, 1))
                .into(),
        ),
    );
    ifd.add_tag(
        DngTag::AsShotNeutral,
        Value::Rational(vec![Rational::new(1, 1); 3]),
    );
    writer.build(ifd).unwrap();
    let metadata = rpe_core::decode(&path).unwrap().metadata;
    let catalog = Catalog::open(root.join("test.rpedb")).unwrap();
    catalog
        .insert_asset(&NewAsset {
            file_size: path.metadata().unwrap().len(),
            path,
            filename: "neutral.dng".into(),
            content_hash: "generated".into(),
            captured_at: None,
            metadata,
            develop: DevelopSettings {
                profile: Profile::Linear,
                ..Default::default()
            },
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
}

fn linear_profile() -> Vec<u8> {
    let mut p = ColorProfile::new_srgb();
    p.cicp = None;
    let linear = Some(ToneReprCurve::Parametric(vec![1.]));
    p.red_trc = linear.clone();
    p.green_trc = linear.clone();
    p.blue_trc = linear;
    // Exercise reassembly of a profile spanning multiple JPEG APP2 markers.
    p.description = Some(ProfileText::Localizable(vec![LocalizableString::new(
        "en".into(),
        "US".into(),
        "Synthetic linear RGB ".repeat(1800),
    )]));
    let bytes = p.encode().unwrap();
    assert!(bytes.len() > 65535);
    bytes
}

#[test]
fn converts_once_embeds_exact_bytes_and_preserves_default_render() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    asset(root);
    let icc = root.join("Linear RGB.icc");
    let original = linear_profile();
    std::fs::write(&icc, &original).unwrap();
    let png = root.join("before.png");
    render(root).arg("--out").arg(&png).assert().success();
    let before = std::fs::read(&png).unwrap();
    let baseline = image::load_from_memory(&before).unwrap().to_rgb8();
    assert!(baseline.get_pixel(10, 10)[0].abs_diff(124) <= 1);
    for mode in [None, Some("perceptual")] {
        let path = root.join(if mode.is_none() {
            "relative.JPG"
        } else {
            "perceptual.jpeg"
        });
        let mut cmd = render(root);
        cmd.arg("--out")
            .arg(&path)
            .arg("--output-profile")
            .arg(&icc);
        if let Some(value) = mode {
            cmd.args(["--intent", value]);
        }
        cmd.assert().success().stdout(contains("wrote"));
        let jpeg = std::fs::read(path).unwrap();
        let mut decoder = JpegDecoder::new(Cursor::new(&jpeg)).unwrap();
        assert_eq!(decoder.dimensions(), (64, 32));
        assert_eq!(
            decoder.icc_profile().unwrap().as_deref(),
            Some(original.as_slice())
        );
        let rgb = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert!(rgb.get_pixel(10, 10).0.iter().all(|v| v.abs_diff(51) <= 2));
    }
    let no_profile = root.join("default.jpg");
    render(root)
        .arg("--out")
        .arg(&no_profile)
        .assert()
        .success();
    let jpeg = std::fs::read(&no_profile).unwrap();
    assert!(JpegDecoder::new(Cursor::new(&jpeg))
        .unwrap()
        .icc_profile()
        .unwrap()
        .is_none());
    assert!(
        image::load_from_memory(&jpeg)
            .unwrap()
            .to_rgb8()
            .get_pixel(10, 10)[0]
            .abs_diff(124)
            <= 2
    );
    let after = root.join("after.png");
    render(root).arg("--out").arg(&after).assert().success();
    assert_eq!(before, std::fs::read(after).unwrap());
}

#[test]
fn invalid_profile_or_destination_cannot_fall_back_to_untagged_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    asset(root);
    let bad = root.join("invalid.icc");
    let out = root.join("photo.jpg");
    for contents in [vec![1, 2, 3], vec![0; rpe_icc::MAX_PROFILE_BYTES + 1]] {
        std::fs::write(&bad, contents).unwrap();
        render(root)
            .arg("--out")
            .arg(&out)
            .arg("--output-profile")
            .arg(&bad)
            .assert()
            .failure()
            .stderr(contains("ICC profile"));
        assert!(!out.exists());
    }
    render(root)
        .arg("--out")
        .arg(root.join("image.png"))
        .arg("--output-profile")
        .arg(&bad)
        .assert()
        .failure()
        .stderr(contains(".jpg"));
    render(root)
        .arg("--output-profile")
        .arg(&bad)
        .assert()
        .failure()
        .stderr(contains("--out"));
    render(root)
        .args(["--intent", "perceptual"])
        .assert()
        .failure()
        .stderr(contains("--output-profile"));
    std::fs::write(&out, b"preserved").unwrap();
    std::fs::write(&bad, linear_profile()).unwrap();
    render(root)
        .arg("--out")
        .arg(&out)
        .arg("--output-profile")
        .arg(&bad)
        .assert()
        .failure();
    assert_eq!(std::fs::read(&out).unwrap(), b"preserved");
}
