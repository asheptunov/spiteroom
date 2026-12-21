//! Optional camera-specific inputs for DCP diagnostics. Keep decoder types
//! at the RAW boundary and avoid any additional I/O on normal render paths.
use rawler::decoders::{FormatHint, WellKnownIFD};
use rawler::formats::tiff::Value;
use rawler::rawsource::RawSource;
use rawler::tags::DngTag as Tag;

use super::{catch_decoder_panic, CoreError, ImageMetadata, Path, Result};
use crate::dcp::{CameraInput, CameraWhite};

/// Read the characterization for the same RAW that supplied `metadata`.
/// Use DNG IFD 0 for the unique model and calibration data. Native formats
/// use the decoder's make, model and as-shot white balance coefficients.
pub fn dcp_input(path: &Path, metadata: &ImageMetadata) -> Result<CameraInput> {
    read_input(path, |_, _| {
        native_input(&metadata.make, &metadata.model, metadata.wb_coeffs)
    })
}

/// Check a prospective profile edit before a decoded frame is available.
/// Probe the actual source, even if the catalog still remembers a different
/// native camera at the same path. DNG input comes entirely from the root IFD.
pub fn probe_dcp_input(path: &Path, frame: usize) -> Result<CameraInput> {
    read_input(path, |decoder, src| {
        let metadata = super::metadata_probe::probe_metadata(decoder, src, frame)?;
        native_input(&metadata.make, &metadata.model, metadata.wb_coeffs)
    })
}

fn read_input(
    path: &Path,
    native: impl FnOnce(&dyn rawler::decoders::Decoder, &RawSource) -> Result<CameraInput>,
) -> Result<CameraInput> {
    catch_decoder_panic(path, || {
        let src = RawSource::new(path)?;
        let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        if !matches!(decoder.format_hint(), FormatHint::DNG) {
            return native(decoder.as_ref(), &src);
        }
        let root = decoder
            .ifd(WellKnownIFD::Root)
            .map_err(|e| CoreError::Decode(e.to_string()))?
            .ok_or_else(|| invalid("missing root"))?;
        dng_input(|tag| root.get_entry(tag).map(|entry| &entry.value))
    })
}

fn invalid(reason: &str) -> CoreError {
    CoreError::Decode(format!("DCP camera input: {reason}"))
}

fn native_input(make: &str, model: &str, [r, g, b, _]: [f32; 4]) -> Result<CameraInput> {
    let (make, model) = (make.trim(), model.trim());
    if make.is_empty() || model.is_empty() {
        return Err(invalid("missing camera make or model"));
    }
    let name = if model
        .get(..make.len())
        .is_some_and(|m| m.eq_ignore_ascii_case(make))
        && model[make.len()..].starts_with(' ')
    {
        model.to_owned()
    } else {
        format!("{make} {model}")
    };
    Ok(CameraInput::new(
        name,
        CameraWhite::Neutral([r, g, b].map(f32::recip)),
    ))
}

fn dng_input<'a>(tag: impl Fn(Tag) -> Option<&'a Value>) -> Result<CameraInput> {
    let model =
        text(tag(Tag::UniqueCameraModel).ok_or_else(|| invalid("missing UniqueCameraModel"))?)?;
    let mut input = match (tag(Tag::AsShotNeutral), tag(Tag::AsShotWhiteXY)) {
        // DNG 1.7.1 p. 36 also allows SHORT for this tag. Interpret the
        // three coordinates relative to their peak before inverting them.
        (Some(Value::Short(v)), None) => {
            let values = v
                .as_slice()
                .try_into()
                .map_err(|_| invalid("invalid SHORT AsShotNeutral count"))?;
            CameraInput::from_short_neutral(model, values)
                .map_err(|_| invalid("invalid SHORT AsShotNeutral"))?
        }
        (Some(n), None) => CameraInput::new(model, CameraWhite::Neutral(unsigned(n)?)),
        (None, Some(xy)) => CameraInput::new(model, CameraWhite::Xy(unsigned(xy)?)),
        _ => return Err(invalid("expected one as-shot white")),
    };
    if let Some(v) = tag(Tag::AnalogBalance) {
        input.analog_balance = unsigned(v)?;
    }
    if let Some(v) = tag(Tag::CameraCalibrationSignature) {
        input.calibration_signature = text(v)?;
    }
    for (cc, key) in input
        .calibration
        .iter_mut()
        .zip([Tag::CameraCalibration1, Tag::CameraCalibration2])
    {
        if let Some(v) = tag(key) {
            let m = signed::<9>(v)?;
            *cc = std::array::from_fn(|i| std::array::from_fn(|j| m[3 * i + j]));
        }
    }
    if let Some(v) = tag(Tag::BaselineExposure) {
        input.baseline_exposure = Some(signed::<1>(v)?[0]);
    }
    Ok(input)
}

fn text(value: &Value) -> Result<String> {
    let bytes = match value {
        Value::Ascii(s) => s.as_bytes(),
        Value::Byte(bytes) => bytes,
        _ => return Err(invalid("invalid string type")),
    };
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.len() > 4096 || bytes.contains(&0) {
        return Err(invalid("invalid string"));
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| invalid("invalid UTF-8"))
}

fn unsigned<const N: usize>(value: &Value) -> Result<[f32; N]> {
    if let Value::Rational(v) = value {
        if v.len() == N && v.iter().all(|r| r.d != 0) {
            return Ok(std::array::from_fn(|i| v[i].n as f32 / v[i].d as f32));
        }
    }
    Err(invalid("invalid rational array"))
}

fn signed<const N: usize>(value: &Value) -> Result<[f32; N]> {
    if let Value::SRational(v) = value {
        if v.len() == N && v.iter().all(|r| r.d != 0) {
            return Ok(std::array::from_fn(|i| v[i].n as f32 / v[i].d as f32));
        }
    }
    Err(invalid("invalid signed rational array"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawler::formats::tiff::{Rational, SRational, TiffWriter};

    #[test]
    fn native_names_are_complete_and_neutrals_reciprocal() {
        for model in [" Body ", "Vendor Body"] {
            let input = native_input("Vendor", model, [2., 1., 4., 1.]).unwrap();
            assert_eq!(input.unique_camera_model, "Vendor Body");
            let CameraWhite::Neutral(n) = input.white else {
                panic!()
            };
            assert_eq!(n, [0.5, 1., 0.25]);
        }
        assert!(native_input("", "Body", [1.; 4]).is_err());
    }

    #[test]
    fn root_tags_override_native_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.dng");
        let writer = TiffWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut root = writer.new_directory();
        root.add_tag(Tag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
        root.add_tag(Tag::UniqueCameraModel, "Vendor Camera");
        root.add_tag(
            Tag::CameraCalibrationSignature,
            Value::Byte(b"Unit\0".to_vec()),
        );
        root.add_tag(
            Tag::CameraCalibration1,
            Value::SRational(
                [1, 2, 3, 4, 5, 6, 7, 8, 9]
                    .map(|n| SRational::new(n, 2))
                    .to_vec(),
            ),
        );
        root.add_tag(
            Tag::BaselineExposure,
            Value::SRational(vec![SRational::new(-3, 4)]),
        );
        root.add_tag(
            Tag::AnalogBalance,
            Value::Rational([1, 2, 4].map(|n| Rational::new(n, 1)).to_vec()),
        );
        root.add_tag(
            Tag::AsShotNeutral,
            Value::Rational([2, 1, 4].map(|d| Rational::new(1, d)).to_vec()),
        );
        writer.build(root).unwrap();
        let metadata: ImageMetadata = serde_json::from_value(serde_json::json!({
            "make":"Other","model":"Body","orientation":"Normal","width":10,"height":10,
            "cfa_pattern":"RGGB","cpp":1,"bits_per_sample":12,"white_level":4095,
            "black_levels":[0.],"wb_coeffs":[1.,1.,1.,1.]
        }))
        .unwrap();
        let input = dcp_input(&path, &metadata).unwrap();
        let probed = probe_dcp_input(&path, 0).unwrap();
        assert_eq!(probed.unique_camera_model, input.unique_camera_model);
        assert_eq!(probed.baseline_exposure, input.baseline_exposure);
        assert!(probe_dcp_input(&dir.path().join("missing.arw"), 0).is_err());
        assert_eq!(input.unique_camera_model, "Vendor Camera");
        assert_eq!(input.calibration_signature, "Unit");
        assert_eq!(input.calibration[0][1], [2., 2.5, 3.]);
        assert_eq!(input.calibration[1], crate::metadata::IDENTITY_COLOR_MATRIX);
        assert_eq!(input.analog_balance, [1., 2., 4.]);
        assert_eq!(input.baseline_exposure, Some(-0.75));
        let CameraWhite::Neutral(n) = input.white else {
            panic!()
        };
        assert_eq!(n, [0.5, 1., 0.25]);
    }

    #[test]
    fn malformed_tags_are_errors() {
        assert!(unsigned::<3>(&Value::Short(vec![1, 2, 3])).is_err());
        assert!(signed::<1>(&Value::SRational(vec![SRational::new(1, 0)])).is_err());
        assert!(text(&Value::Byte(vec![1, 0, 1])).is_err());
        assert!(text(&Value::Short(vec![])).is_err());
        let model = Value::Byte(b"Vendor Camera\0".to_vec());
        let xy = Value::Rational(vec![Rational::new(1, 3); 2]);
        let input = dng_input(|tag| match tag {
            Tag::UniqueCameraModel => Some(&model),
            Tag::AsShotWhiteXY => Some(&xy),
            _ => None,
        })
        .unwrap();
        assert!(matches!(input.white, CameraWhite::Xy(_)));
        assert!(dng_input(|_| Some(&model)).is_err());
    }
}
