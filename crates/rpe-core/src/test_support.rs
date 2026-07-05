//! Shared support for fixture-gated integration tests — **not part of the
//! engine API** (`#[doc(hidden)]`). Lives in the library (not a test module)
//! so downstream crates' integration tests (e.g. `rpe-catalog`) share one
//! fixture contract instead of re-implementing the presence-check dance.

use std::path::PathBuf;

use crate::develop::{DevelopSettings, WhiteBalance};

/// The dev-local `samples/` fixture directory at the workspace root, populated
/// by `scripts/fetch-sample.sh` from the private `test-fixtures` release.
pub fn samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// Resolve fixture files under `samples/`, or signal the caller to skip.
///
/// Returns the paths when every named fixture is present. When any is missing,
/// logs a skip and returns `None` so the test can bail cleanly — **unless**
/// `RPE_REQUIRE_SAMPLES` is set (CI jobs that fetch fixtures set it), in which
/// case absence panics: a broken fetch must fail the gate, not silently pass.
pub fn fixtures_or_skip(names: &[&str]) -> Option<Vec<PathBuf>> {
    let dir = samples_dir();
    let paths: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
    if paths.iter().all(|p| p.exists()) {
        return Some(paths);
    }
    assert!(
        std::env::var_os("RPE_REQUIRE_SAMPLES").is_none(),
        "RPE_REQUIRE_SAMPLES is set but fixtures are missing under {} — \
         run scripts/fetch-sample.sh",
        dir.display()
    );
    eprintln!(
        "skipping: sample fixtures not present under {}",
        dir.display()
    );
    None
}

/// As-shot temp/tint of the `DSC00121` reference as Lightroom reports it —
/// the Lightroom slider sweeps vary temp/tint about these values, so the
/// Custom-WB parity cases anchor here.
pub const DSC00121_AS_SHOT: (f32, f32) = (5500.0, 7.0);

/// The Lightroom single-slider sweep exports for `DSC00121.ARW`: pairs of
/// `(reference fixture name, settings that should reproduce it)`. One table
/// shared by the calibration fitter (`examples/calibrate.rs`) and the CI
/// parity gate (`tests/parity_samples.rs`), so a sample can't silently mean
/// different settings in the two.
///
/// `family` filters to one slider's sweep (e.g. `"contrast"`); pass `None`
/// for all of them.
pub fn lr_sweep_cases(family: Option<&str>) -> Vec<(String, DevelopSettings)> {
    let mut out: Vec<(String, DevelopSettings)> = Vec::new();
    let mut push = |fam: &str, file: String, s: DevelopSettings| {
        if family.is_none_or(|f| f == fam) {
            out.push((file, s));
        }
    };

    let slider = |slider: &str, v: f32| -> DevelopSettings {
        let mut s = DevelopSettings::default();
        match slider {
            "contrast" => s.contrast = v,
            "highlights" => s.highlights = v,
            "shadows" => s.shadows = v,
            "whites" => s.whites = v,
            "blacks" => s.blacks = v,
            "vibrance" => s.vibrance = v,
            "saturation" => s.saturation = v,
            "dehaze" => s.dehaze = v,
            other => unreachable!("unknown slider '{other}'"),
        }
        s
    };
    let wb = |temp: f32, tint: f32| DevelopSettings {
        white_balance: WhiteBalance::Custom {
            temperature: temp,
            tint,
        },
        ..Default::default()
    };

    for v in [-3.0f32, -2.0, -1.0, 1.0, 2.0, 3.0] {
        push(
            "exposure",
            format!("DSC00121-lr-exposure{v:+.0}.jpg"),
            DevelopSettings {
                exposure: v,
                ..Default::default()
            },
        );
    }
    for fam in [
        "contrast",
        "highlights",
        "shadows",
        "whites",
        "blacks",
        "vibrance",
        "saturation",
        "dehaze",
    ] {
        for v in [-100.0f32, -50.0, -25.0, 25.0, 50.0, 100.0] {
            push(fam, format!("DSC00121-lr-{fam}{v:+.0}.jpg"), slider(fam, v));
        }
    }
    push(
        "mono",
        "DSC00121-lr-bw.jpg".to_string(),
        DevelopSettings {
            profile: crate::develop::Profile::Monochrome,
            ..Default::default()
        },
    );
    let (as_shot_temp, as_shot_tint) = DSC00121_AS_SHOT;
    for k in [3500.0f32, 4500.0, 6500.0, 7500.0] {
        push(
            "temp",
            format!("DSC00121-lr-temp-{k:.0}k.jpg"),
            wb(k, as_shot_tint),
        );
    }
    for t in [-23.0f32, -13.0, -3.0, 17.0, 27.0, 37.0] {
        push(
            "tint",
            format!("DSC00121-lr-tint{t:+.0}.jpg"),
            wb(as_shot_temp, t),
        );
    }
    out
}
