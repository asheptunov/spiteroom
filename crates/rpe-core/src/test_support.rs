//! Shared support for fixture-gated integration tests — **not part of the
//! engine API** (`#[doc(hidden)]`). Lives in the library (not a test module)
//! so downstream crates' integration tests (e.g. `rpe-catalog`) share one
//! fixture contract instead of re-implementing the presence-check dance.

use std::path::PathBuf;

use crate::develop::{DevelopSettings, Profile, WhiteBalance};

/// Fuji X-Trans 6×6 repeat, row-major, starting at a decoder-reported phase.
/// The two mixed rows have opposite R/B ordering across their halves.
pub const XTRANS: &str = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";

/// Fixtures from the private `test-fixtures` release. The simulator
/// test app carries them next to its executable.
pub fn samples_dir() -> PathBuf {
    if cfg!(all(target_os = "ios", target_abi = "sim")) {
        let executable = std::env::current_exe().expect("locate the simulator test app");
        return executable
            .parent()
            .expect("the simulator test executable has an app directory")
            .join("samples");
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// Simulator test apps always require their packaged fixtures.
pub fn samples_required() -> bool {
    cfg!(all(target_os = "ios", target_abi = "sim"))
        || std::env::var_os("RPE_REQUIRE_SAMPLES").is_some()
}

/// Resolve fixture files under `samples/`, or signal the caller to skip.
///
/// Returns the paths when every named fixture is present. When any is missing,
/// logs a skip and returns `None` so the test can bail cleanly. Simulator
/// test apps and runs with `RPE_REQUIRE_SAMPLES` set fail on missing fixtures.
pub fn fixtures_or_skip(names: &[&str]) -> Option<Vec<PathBuf>> {
    let dir = samples_dir();
    let paths: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
    if paths.iter().all(|p| p.exists()) {
        return Some(paths);
    }
    assert!(
        !samples_required(),
        "Required fixtures are missing under {} — \
         run scripts/fetch-sample.sh",
        dir.display()
    );
    eprintln!(
        "skipping: sample fixtures not present under {}",
        dir.display()
    );
    None
}

/// The Lightroom defaults export for `DSC00121.ARW` — the base-profile parity
/// reference (all sweeps below vary one slider away from this render).
pub const LR_DEFAULTS_REF: &str = "DSC00121-lightroom-defaults-rendered.jpg";

/// The high-ISO robin (`DSC08132.ARW`) and its Lightroom defaults export —
/// the chroma-noise reference pair for the micro-detail gate (#89): LR's
/// default color NR leaves it speckle-free (luma grain remains), ours doesn't.
pub const ROBIN_RAW: &str = "DSC08132.ARW";
pub const ROBIN_LR_DEFAULTS_REF: &str = "DSC08132-lightroom-defaults-rendered.jpg";

/// A named full-resolution crop scored by the micro-detail gate
/// (`tests/micro_samples.rs`) with `crate::micro`'s 1:1 and no-reference
/// metrics — the artifacts the resizing parity metric can't see.
pub struct MicroCrop {
    /// Baseline key (`tests/micro_baseline.json`).
    pub key: &'static str,
    /// RAW fixture and its full-res Lightroom defaults export.
    pub raw: &'static str,
    pub reference: &'static str,
    /// `(x, y, w, h)` in final output pixels. These fixtures are upright
    /// (orientation Normal), so output pixels == roi pixels and the rect can
    /// drive both the region render and the reference crop.
    pub rect: (u32, u32, u32, u32),
}

/// The micro-detail crop table: for each reference photo, one crop where fine
/// repeating texture invites demosaic false color / moiré, and one flat
/// (defocused) crop where any high-pass chroma is pure noise speckle.
pub const MICRO_CROPS: &[MicroCrop] = &[
    MicroCrop {
        key: "DSC00121-feather",
        raw: "DSC00121.ARW",
        reference: LR_DEFAULTS_REF,
        rect: (2950, 1950, 512, 512), // wing feathers: the #89 moiré exhibit
    },
    MicroCrop {
        key: "DSC00121-flatbg",
        raw: "DSC00121.ARW",
        reference: LR_DEFAULTS_REF,
        rect: (6400, 1200, 512, 512), // smooth bokeh: base-ISO noise floor
    },
    MicroCrop {
        key: "DSC08132-breast",
        raw: ROBIN_RAW,
        reference: ROBIN_LR_DEFAULTS_REF,
        rect: (3550, 2950, 512, 512), // breast feathers: high-ISO fine detail
    },
    MicroCrop {
        key: "DSC08132-flatbg",
        raw: ROBIN_RAW,
        reference: ROBIN_LR_DEFAULTS_REF,
        rect: (6800, 2400, 512, 512), // smooth bokeh: the #89 chroma-speckle exhibit
    },
];

/// As-shot temp/tint of the `DSC00121` reference as Lightroom reports it —
/// the Lightroom slider sweeps vary temp/tint about these values, so the
/// Custom-WB parity cases anchor here.
pub const DSC00121_AS_SHOT: (f32, f32) = (5500.0, 7.0);

/// Every sweep family [`lr_sweep_cases`] generates — the canonical list, so
/// tools that iterate families (e.g. the fitter's report mode) can't drift
/// from the case table (which itself iterates this list).
pub const LR_SWEEP_FAMILIES: &[&str] = &[
    "exposure",
    "contrast",
    "highlights",
    "shadows",
    "whites",
    "blacks",
    "vibrance",
    "saturation",
    "temp",
    "tint",
    "dehaze",
    "mono",
];

/// One ratcheted metric for the baseline gates (`tests/parity_samples.rs`,
/// `tests/micro_samples.rs`): `actual` vs the committed `baseline`, with
/// `tolerance` slack and an explicit better-direction.
pub struct RatchetCheck {
    pub name: &'static str,
    pub actual: f32,
    pub baseline: f32,
    pub tolerance: f32,
    /// `false` for scores where bigger is better (e.g. acutance), which
    /// ratchet as a lower bound instead.
    pub higher_is_worse: bool,
}

/// Evaluate one case's [`RatchetCheck`]s: regressions append a message to
/// `failures`; improvements print the "regenerate the baseline" nudge.
pub fn ratchet(key: &str, checks: &[RatchetCheck], failures: &mut Vec<String>) {
    for c in checks {
        let over = c.actual > c.baseline + c.tolerance;
        let under = c.actual + c.tolerance < c.baseline;
        let (regressed, improved) = if c.higher_is_worse {
            (over, under)
        } else {
            (under, over)
        };
        if regressed {
            failures.push(format!(
                "{key}: {} regressed: {:.3} vs baseline {:.3} (±{} tolerance)",
                c.name, c.actual, c.baseline, c.tolerance
            ));
        } else if improved {
            println!(
                "{key}: {} improved: {:.3} vs baseline {:.3} — regenerate the \
                 baseline (RPE_UPDATE_BASELINE=1) to ratchet the gain.",
                c.name, c.actual, c.baseline
            );
        }
    }
}

/// Custom-WB develop settings at `(temperature, tint)`, defaults elsewhere.
pub fn custom_wb_settings(temperature: f32, tint: f32) -> DevelopSettings {
    DevelopSettings {
        white_balance: WhiteBalance::Custom { temperature, tint },
        ..Default::default()
    }
}

/// The Lightroom single-slider sweep exports for `DSC00121.ARW`: pairs of
/// `(reference fixture name, settings that should reproduce it)`. One table
/// shared by the calibration fitter (`examples/calibrate.rs`) and the CI
/// parity gate (`tests/parity_samples.rs`), so a sample can't silently mean
/// different settings in the two.
///
/// `family` filters to one entry of [`LR_SWEEP_FAMILIES`]; pass `None` for
/// all of them.
pub fn lr_sweep_cases(family: Option<&str>) -> Vec<(String, DevelopSettings)> {
    let slider = |name: &str, v: f32| -> DevelopSettings {
        let mut s = DevelopSettings::default();
        assert!(s.set_slider(name, v), "unknown slider '{name}'");
        s
    };
    let (as_shot_temp, as_shot_tint) = DSC00121_AS_SHOT;

    let mut out: Vec<(String, DevelopSettings)> = Vec::new();
    for fam in LR_SWEEP_FAMILIES {
        if family.is_some_and(|f| f != *fam) {
            continue;
        }
        match *fam {
            "exposure" => {
                for v in [-3.0f32, -2.0, -1.0, 1.0, 2.0, 3.0] {
                    out.push((
                        format!("DSC00121-lr-exposure{v:+.0}.jpg"),
                        slider("exposure", v),
                    ));
                }
            }
            "temp" => {
                for k in [3500.0f32, 4500.0, 6500.0, 7500.0] {
                    out.push((
                        format!("DSC00121-lr-temp-{k:.0}k.jpg"),
                        custom_wb_settings(k, as_shot_tint),
                    ));
                }
            }
            "tint" => {
                for t in [-23.0f32, -13.0, -3.0, 17.0, 27.0, 37.0] {
                    out.push((
                        format!("DSC00121-lr-tint{t:+.0}.jpg"),
                        custom_wb_settings(as_shot_temp, t),
                    ));
                }
            }
            "mono" => out.push((
                "DSC00121-lr-bw.jpg".to_string(),
                DevelopSettings {
                    profile: Profile::Monochrome,
                    ..Default::default()
                },
            )),
            fam => {
                for v in [-100.0f32, -50.0, -25.0, 25.0, 50.0, 100.0] {
                    out.push((format!("DSC00121-lr-{fam}{v:+.0}.jpg"), slider(fam, v)));
                }
            }
        }
    }
    out
}

/// Synthetic RGGB DNG and matching standalone camera profile, for testing
/// real file selection, rendering and export without installed profiles.
pub fn dcp_pair() -> (Vec<u8>, Vec<u8>) {
    dcp_pair_with_neutral([1; 3], Some(1))
}

/// Write AsShotNeutral as SHORT, or as RATIONAL with a shared denominator.
pub fn dcp_pair_with_neutral(neutral: [u16; 3], denominator: Option<u16>) -> (Vec<u8>, Vec<u8>) {
    white_pair(TestWhite::Neutral(neutral, denominator))
}

/// A DNG whose XY illuminant needs per-camera calibration and analog balance.
pub fn dcp_pair_with_xy(xy_milli: [u32; 2]) -> (Vec<u8>, Vec<u8>) {
    white_pair(TestWhite::Xy(xy_milli))
}

/// The default 32x16 gradient mosaic.
fn white_pair(white: TestWhite) -> (Vec<u8>, Vec<u8>) {
    let samples = (0..32 * 16).map(|n| 8000 + n * 36).collect::<Vec<u16>>();
    dcp_pair_with_white(white, (32, 16, &samples))
}

enum TestWhite {
    Neutral([u16; 3], Option<u16>),
    Xy([u32; 2]),
}

/// The [`dcp_pair`] camera with a chosen RGGB mosaic, for tests that need
/// recognisable content.
pub fn mosaic_dng(width: u32, height: u32, samples: &[u16]) -> Vec<u8> {
    let white = TestWhite::Neutral([1; 3], Some(1));
    dcp_pair_with_white(white, (width, height, samples)).0
}

/// A linear DNG: three values per pixel, like a camera's sRAW/mRAW file.
pub fn linear_dng() -> Vec<u8> {
    let samples = (0..32 * 16 * 3)
        .map(|n| 8000 + n * 12)
        .collect::<Vec<u16>>();
    mosaic_dng(32, 16, &samples)
}

fn dcp_pair_with_white(white: TestWhite, mosaic: (u32, u32, &[u16])) -> (Vec<u8>, Vec<u8>) {
    use rawler::formats::tiff::{Rational, SRational, TiffWriter, Value};
    use rawler::tags::{DngTag, TiffCommonTag as Tag};
    use std::io::Cursor;
    let mut raw = Cursor::new(Vec::new());
    let mut writer = TiffWriter::new(&mut raw).unwrap();
    let (width, height, samples) = mosaic;
    let linear = samples.len() == (width * height * 3) as usize;
    assert!(linear || samples.len() == (width * height) as usize);
    let offset = writer.write_data_u16_le(samples).unwrap();
    let identity = Value::SRational(
        [1, 0, 0, 0, 1, 0, 0, 0, 1]
            .map(|n| SRational::new(n, 1))
            .into(),
    );
    let mut root = writer.new_directory();
    root.add_tag(DngTag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
    root.add_tag(DngTag::UniqueCameraModel, "Test Camera");
    match white {
        TestWhite::Neutral(neutral, denominator) => {
            root.add_tag(
                DngTag::AsShotNeutral,
                match denominator {
                    None => Value::Short(neutral.into()),
                    Some(d) => {
                        Value::Rational(neutral.map(|n| Rational::new(n.into(), d.into())).into())
                    }
                },
            );
        }
        TestWhite::Xy(xy_milli) => {
            root.add_tag(DngTag::CalibrationIlluminant1, 21u16);
            root.add_tag(
                DngTag::AsShotWhiteXY,
                Value::Rational(xy_milli.map(|v| Rational::new(v, 1000)).into()),
            );
            root.add_tag(
                DngTag::AnalogBalance,
                Value::Rational(vec![
                    Rational::new(5, 4),
                    Rational::new(1, 1),
                    Rational::new(1, 1),
                ]),
            );
            root.add_tag(
                DngTag::CameraCalibration1,
                Value::SRational(
                    [100, 8, 0, 0, 100, 0, 0, 0, 100]
                        .map(|n| SRational::new(n, 100))
                        .into(),
                ),
            );
        }
    }
    root.add_tag(DngTag::ColorMatrix1, identity.clone());
    root.add_tag(Tag::ImageWidth, width);
    root.add_tag(Tag::ImageLength, height);
    if linear {
        root.add_tag(Tag::BitsPerSample, Value::Short(vec![16; 3]));
        root.add_tag(Tag::SamplesPerPixel, 3u16);
        root.add_tag(Tag::PhotometricInt, 34892u16);
    } else {
        root.add_tag(Tag::BitsPerSample, 16u16);
        root.add_tag(Tag::SamplesPerPixel, 1u16);
        root.add_tag(Tag::PhotometricInt, 32803u16);
        root.add_tag(Tag::CFARepeatPatternDim, Value::Short(vec![2, 2]));
        root.add_tag(Tag::CFAPattern, Value::Byte(vec![0, 1, 1, 2]));
    }
    root.add_tag(Tag::Compression, 1u16);
    root.add_tag(Tag::StripOffsets, offset);
    root.add_tag(Tag::StripByteCounts, samples.len() as u32 * 2);
    root.add_tag(Tag::RowsPerStrip, height);
    writer.build(root).unwrap();

    let mut profile = Cursor::new(Vec::new());
    let writer = TiffWriter::new(&mut profile).unwrap();
    let mut root = writer.new_directory();
    root.add_tag(DngTag::UniqueCameraModel, "Test Camera");
    root.add_tag(DngTag::ProfileName, "Synthetic profile");
    root.add_tag(DngTag::ColorMatrix1, identity);
    root.add_tag(DngTag::CalibrationIlluminant1, 21u16);
    root.add_tag(
        DngTag::BaselineExposureOffset,
        Value::SRational(vec![SRational::new(-1, 1)]),
    );
    writer.build(root).unwrap();
    let mut bytes = profile.into_inner();
    let magic = if bytes[0] == b'I' { b"RC" } else { b"CR" };
    bytes[2..4].copy_from_slice(magic);
    (raw.into_inner(), bytes)
}

/// Switch an edit to V2 for a test that studies one filter. Like
/// `upgrade_process`, with every improvement in `v2_options` off.
pub fn plain_v2(edit: &mut DevelopSettings) -> bool {
    let upgraded = edit.upgrade_process();
    if upgraded {
        crate::develop::keep_v2_options(edit, &DevelopSettings::default());
    }
    upgraded
}

/// Make an edit as 0.6.0 did, with a switch for each of those improvements.
pub fn saved_in_v2_0(edit: &mut DevelopSettings) {
    plain_v2(edit);
    edit.v2_minor = crate::develop::V2Minor::V2_0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_camera_profile_matches_the_mosaic() {
        let (dng, dcp) = dcp_pair();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.dng");
        std::fs::write(&path, dng).unwrap();
        let raw = crate::decode(&path).unwrap();
        let input = crate::raw::dcp_input(&path, &raw.metadata).unwrap();
        let p = crate::dcp::CameraProfile::parse(&dcp).unwrap();
        assert_eq!(p.transform(&input).unwrap().baseline_ev, -1.);
    }

    #[test]
    fn sweep_families_partition_the_full_table() {
        let all = lr_sweep_cases(None);
        assert_eq!(all.len(), 65);
        let by_family: usize = LR_SWEEP_FAMILIES
            .iter()
            .map(|f| {
                let cases = lr_sweep_cases(Some(f));
                assert!(!cases.is_empty(), "family '{f}' generates no cases");
                cases.len()
            })
            .sum();
        assert_eq!(by_family, all.len(), "families must partition the table");
        assert!(lr_sweep_cases(Some("bogus")).is_empty());
    }

    #[test]
    fn ratchet_respects_tolerance_and_direction() {
        let check = |actual, higher_is_worse| RatchetCheck {
            name: "m",
            actual,
            baseline: 1.0,
            tolerance: 0.1,
            higher_is_worse,
        };
        let failures_for = |c: RatchetCheck| {
            let mut f = Vec::new();
            ratchet("case", &[c], &mut f);
            f
        };
        // Within tolerance either way: no failure.
        assert!(failures_for(check(1.05, true)).is_empty());
        assert!(failures_for(check(0.95, false)).is_empty());
        // Higher-is-worse regresses above, improves below.
        assert_eq!(failures_for(check(1.2, true)).len(), 1);
        assert!(failures_for(check(0.8, true)).is_empty());
        // Lower bound (higher is better) flips both directions.
        assert_eq!(failures_for(check(0.8, false)).len(), 1);
        assert!(failures_for(check(1.2, false)).is_empty());
        // Messages carry the case key and metric name.
        assert!(failures_for(check(1.2, true))[0].starts_with("case: m regressed"));
    }

    #[test]
    fn custom_wb_settings_only_touches_white_balance() {
        assert_eq!(
            custom_wb_settings(6500.0, 12.0),
            DevelopSettings {
                white_balance: WhiteBalance::Custom {
                    temperature: 6500.0,
                    tint: 12.0
                },
                ..Default::default()
            }
        );
    }
}
