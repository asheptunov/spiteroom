use super::*;

/// A stand-in for a photo: a middle tone and a bright area that respond to
/// Exposure, Shadows and Highlights roughly as a render does.
fn scene(middle: f32, bright: f32) -> impl Fn(&DevelopSettings) -> Result<Tone> {
    move |s| {
        let gain = 2f32.powf(s.exposure / 2.2);
        let peak = bright * gain * (1.0 + s.highlights / 400.0);
        Ok(Tone {
            median: (middle * gain + s.shadows / 400.0).min(1.0),
            p95: peak.min(1.0),
            blown: ((peak - 1.0) / 2.0).clamp(0.0, 1.0),
            crushed: 0.0,
        })
    }
}

fn run(middle: f32, bright: f32, dark_scene: bool) -> (DevelopSettings, Tone, Vec<String>) {
    let mut settings = DevelopSettings::default();
    let mut notes = Vec::new();
    let tone = scene(middle, bright);
    let before = tone(&settings).unwrap();
    let after = fix_tone(tone, &mut settings, before, dark_scene, &mut notes).unwrap();
    (settings, after, notes)
}

#[test]
fn a_well_exposed_photo_is_left_alone() {
    let (settings, _, notes) = run(0.42, 0.9, false);
    assert_eq!(settings, DevelopSettings::default());
    assert!(notes.is_empty(), "{notes:?}");
}

#[test]
fn an_underexposed_photo_is_brightened_toward_the_middle() {
    let (settings, after, _) = run(0.18, 0.4, false);
    assert!(settings.exposure > 0.5, "{}", settings.exposure);
    assert!((0.3..0.42).contains(&after.median), "{after:?}");
}

#[test]
fn brightening_stops_before_highlights_are_lost() {
    let (settings, after, _) = run(0.18, 0.95, false);
    assert!(after.blown <= 0.006, "{after:?}");
    assert!(settings.exposure < 0.3, "{}", settings.exposure);
    assert!(settings.shadows > 0.0, "shadows carry the rest");
}

#[test]
fn a_night_photo_stays_dark() {
    let (settings, _, notes) = run(0.18, 0.4, true);
    assert_eq!(settings.exposure, 0.0, "{notes:?}");
}

#[test]
fn an_overexposed_photo_is_darkened() {
    let (settings, after, _) = run(0.8, 1.1, false);
    assert!(settings.exposure < -0.3, "{}", settings.exposure);
    assert!((0.5..0.7).contains(&after.median), "{after:?}");
}

#[test]
fn highlights_that_do_not_respond_are_reported_not_forced() {
    let mut settings = DevelopSettings::default();
    let mut notes = Vec::new();
    let lost = Tone {
        median: 0.4,
        p95: 1.0,
        blown: 0.03,
        crushed: 0.0,
    };
    fix_tone(|_| Ok(lost), &mut settings, lost, false, &mut notes).unwrap();
    assert_eq!(settings.highlights, 0.0);
    assert!(notes[0].contains("can't be recovered"), "{notes:?}");
}

#[test]
fn light_level_tells_night_from_day() {
    let mut asset = crate::testing::asset(1, "a.CR2", "2026-01-01T10:00:00");
    let mut set = |f, t, iso| {
        asset.metadata.aperture = Some(f);
        asset.metadata.shutter_speed = Some(t);
        asset.metadata.iso = Some(iso);
        is_dark_scene(&asset)
    };
    assert!(!set(8.0, 1.0 / 250.0, 100));
    assert!(set(1.8, 1.0 / 30.0, 6400));
}

#[test]
fn noise_reduction_stops_when_fine_and_backs_out_when_it_does_not_help() {
    let level = |grain: f32, helps: bool| {
        let mut settings = DevelopSettings::default();
        let noise = |s: &DevelopSettings| {
            let share = if helps { 1.0 - s.luma_nr / 80.0 } else { 1.0 };
            Ok(Noise {
                luminance: grain * share,
                color: 0.0,
            })
        };
        let before = noise(&settings).unwrap();
        let after = reduce(&mut settings, before, &GRAIN, noise).unwrap();
        (settings.luma_nr, after.luminance)
    };
    assert_eq!(level(FINE_GRAIN * 0.9, true).0, 0.0);
    assert_eq!(level(FINE_GRAIN * 1.3, true).0, 20.0);
    assert_eq!(level(FINE_GRAIN * 50.0, true).0, 60.0);
    assert_eq!(level(FINE_GRAIN * 50.0, false), (0.0, FINE_GRAIN * 50.0));
}
