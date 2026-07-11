//! Fixture-gated check that the calibrated as-shot white-balance *label* matches
//! Lightroom's reported reading for `DSC00121.ARW` (#38 acceptance: the derived
//! as-shot temp/tint reads ≈ 5500K / +7). Skips when the sample isn't present.

use rpe_core::calibration::Calibration;
use rpe_core::decode;
use rpe_core::test_support::{fixtures_or_skip, DSC00121_AS_SHOT};

#[test]
fn dsc00121_as_shot_label_matches_lightroom() {
    let Some(paths) = fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    let raw = decode(&paths[0]).expect("decode DSC00121.ARW");

    let (t0, tint0) = raw.as_shot_temp_tint();
    let (temp, tint) = Calibration::default().as_shot_wb_label(t0, tint0);
    let (want_temp, want_tint) = DSC00121_AS_SHOT;

    assert!(
        (temp - want_temp).abs() <= 200.0,
        "as-shot label temperature {temp:.0}K should read ~{want_temp:.0}K (Lightroom); \
         raw estimate was {t0:.0}K"
    );
    assert!(
        (tint - want_tint).abs() <= 3.0,
        "as-shot label tint {tint:+.1} should read ~{want_tint:+.1} (Lightroom, + = magenta); \
         raw estimate was {tint0:+.1}"
    );
}
