use std::path::Path;

use rawler::decoders::{Decoder, FormatHint, WellKnownIFD};
use rawler::formats::tiff::Value;
use rawler::rawsource::RawSource;
use rawler::tags::DngTag;

use super::{catch_decoder_panic, CoreError, Result};

/// Probe DNG BaselineExposure (50730) in EV for calibration experiments.
/// Opens the RAW independently without decoding pixels or applying any gain.
/// This excludes the profile's separate BaselineExposureOffset (51109).
///
/// Returns None for other supported formats, absent tags and malformed values.
/// Zero EV is an explicit value. File and decoder errors propagate.
pub fn dng_baseline_exposure(path: &Path) -> Result<Option<f32>> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    catch_decoder_panic(path, || {
        let src = RawSource::new(path)?;
        let decoder = rawler::get_decoder(&src).map_err(|e| CoreError::Unsupported {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        baseline_ev(decoder.as_ref())
    })
}

/// Only a three-channel integer neutral carries the scale corrected on V2
/// upgrade. Avoid guessing from the magnitude of the decoder's reciprocals.
pub(super) fn short_gains(decoder: &dyn Decoder) -> Option<[f32; 3]> {
    if !matches!(decoder.format_hint(), FormatHint::DNG) {
        return None;
    }
    let root = decoder.ifd(WellKnownIFD::Root).ok()??;
    if root.get_entry(DngTag::AsShotWhiteXY).is_some() {
        return None;
    }
    let Value::Short(v) = &root.get_entry(DngTag::AsShotNeutral)?.value else {
        return None;
    };
    let neutral = crate::dcp::short_neutral(v.as_slice().try_into().ok()?).ok()?;
    Some(neutral.map(f32::recip))
}

/// Reuse the active decoder on the render path. Rawler 0.7.2 copies
/// BaselineExposure to this IFD and leaves the mosaic unscaled.
pub(super) fn baseline_ev(decoder: &dyn Decoder) -> Result<Option<f32>> {
    if !matches!(decoder.format_hint(), FormatHint::DNG) {
        return Ok(None);
    }
    let tags = decoder
        .ifd(WellKnownIFD::VirtualDngRootTags)
        .map_err(|e| CoreError::Decode(e.to_string()))?;
    let entry = tags
        .as_ref()
        .and_then(|ifd| ifd.get_entry(DngTag::BaselineExposure));
    let Some(Value::SRational(values)) = entry.map(|entry| &entry.value) else {
        return Ok(None);
    };
    Ok(match values.as_slice() {
        [r] if r.d != 0 => Some(r.n as f32 / r.d as f32),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawler::formats::tiff::{SRational, TiffWriter};
    use rawler::tags::TiffCommonTag;

    // Metadata-only TIFFs exercise the actual decoder without any sensor data.
    fn probe(dng: bool, value: Option<Value>) -> Option<f32> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.dng");
        let writer = TiffWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut root = writer.new_directory();
        if dng {
            root.add_tag(DngTag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
        } else {
            // A supported non-DNG decoder, deliberately given a misleading suffix.
            root.add_tag(TiffCommonTag::Make, "KODAK");
            root.add_tag(TiffCommonTag::Model, "DCS460D         FILE VERSION 3");
        }
        root.add_tag(DngTag::BaselineExposureOffset, rational(2, 1));
        if let Some(value) = value {
            root.add_tag(DngTag::BaselineExposure, value);
        }
        writer.build(root).unwrap();
        dng_baseline_exposure(&path).unwrap()
    }

    #[test]
    fn short_neutral_requires_three_positive_coordinates_without_white_xy() {
        use rawler::formats::tiff::Rational;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neutral.dng");
        let read = |values: Vec<u16>, xy: bool| {
            let writer = TiffWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
            let mut root = writer.new_directory();
            root.add_tag(DngTag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
            root.add_tag(DngTag::UniqueCameraModel, "Test Camera");
            root.add_tag(DngTag::AsShotNeutral, Value::Short(values));
            if xy {
                root.add_tag(
                    DngTag::AsShotWhiteXY,
                    Value::Rational(vec![Rational::new(1, 3); 2]),
                );
            }
            writer.build(root).unwrap();
            let src = RawSource::new(&path).unwrap();
            short_gains(rawler::get_decoder(&src).unwrap().as_ref())
        };
        assert_eq!(read(vec![4, 1, 2], false), Some([1., 4., 2.]));
        assert_eq!(read(vec![4, 1, 2], true), None);
        for malformed in [vec![1, 2], vec![4, 0, 1], vec![1, 2, 3, 4]] {
            assert_eq!(read(malformed, false), None);
        }
    }

    fn rational(n: i32, d: i32) -> Value {
        Value::SRational(vec![SRational::new(n, d)])
    }

    #[test]
    fn signed_ev_does_not_include_profile_offset() {
        assert_eq!(probe(true, Some(rational(3, 4))), Some(0.75));
        assert_eq!(probe(true, Some(rational(-1, 2))), Some(-0.5));
        assert_eq!(probe(true, Some(rational(0, 1))), Some(0.0));
    }

    #[test]
    fn missing_malformed_and_non_dng_values_are_ignored() {
        assert_eq!(probe(true, None), None);
        assert_eq!(probe(true, Some(rational(1, 0))), None);
        assert_eq!(probe(true, Some(Value::Short(vec![1]))), None);
        let multiple = Value::SRational(vec![SRational::new(1, 2); 2]);
        assert_eq!(probe(true, Some(multiple)), None);
        assert_eq!(probe(false, Some(rational(1, 2))), None);
    }

    #[test]
    fn unreadable_source_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.dng");
        assert!(matches!(
            dng_baseline_exposure(&path),
            Err(CoreError::NotFound(_))
        ));
        std::fs::write(&path, b"broken DNG").unwrap();
        assert!(dng_baseline_exposure(&path).is_err());
    }
}
