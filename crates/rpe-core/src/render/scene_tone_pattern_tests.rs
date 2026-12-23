use super::*;
use crate::render::tests::{synth_raw, XTRANS};

#[test]
fn the_guide_stabilizes_all_stripe_phases_without_changing_clipping_evidence() {
    for pattern in ["RGGB", XTRANS] {
        for (dx, dy) in [(1, 0), (0, 1), (1, 1), (1, -1)] {
            let mut old = Vec::new();
            let mut new = Vec::new();
            for phase in 0..24 {
                let mut raw = synth_raw(6144, 24, 16383, [1.; 4], None, |x, y| {
                    let column = (x as i32 * dx + y as i32 * dy + phase).rem_euclid(24);
                    match column {
                        6..=9 => 499,
                        10..=13 => 262,
                        _ => 362,
                    }
                });
                raw.metadata.cfa_pattern = pattern.into();
                raw.metadata.black_levels = vec![0.; pattern.len()];
                let prior = Field::sample(&raw, [1.; 3], false, None).unwrap();
                let current = Field::sample(&raw, [1.; 3], true, None).unwrap();
                assert_eq!(prior.channels, current.channels);
                old.push(prior.values[0]);
                new.push(current.values[0]);
            }
            let span = |samples: &[f32]| {
                let min = samples.iter().copied().reduce(f32::min).unwrap();
                let max = samples.iter().copied().reduce(f32::max).unwrap();
                max - min
            };
            assert!(span(&old) > 0.3);
            if dx == 0 || dy == 0 {
                assert!(span(&new) < 1e-5);
            } else {
                assert!(span(&new) < 0.55 * span(&old));
            }
        }
    }
}

#[test]
fn sensor_black_hard_edges_and_monotone_slopes_keep_the_center_sample() {
    for (center, values) in [
        (-11., [-10.5; 4]),
        (-6., [-8., -5., -5., -5.]),
        (-6., [-5.9, -6.3, -6.4, -5.5]),
        (-6., [-4.; 4]),
    ] {
        assert_eq!(texture_guide(center, values), center);
    }
    assert_eq!(texture_guide(-9., [-8.5; 4]), -8.75);
    assert_eq!(texture_guide(-6., [-5.5; 4]), -5.5);
}

#[test]
fn odd_boundaries_keep_the_same_highlight_evidence_and_ignore_margins() {
    let mut raw = synth_raw(
        6149,
        252,
        16383,
        [1.; 4],
        Some([3, 5, 6143, 241]),
        |x, y| {
            if !(3..6146).contains(&x) || !(5..246).contains(&y) {
                0
            } else {
                15000 + ((x * 37 + y * 13) % 1240) as u16
            }
        },
    );
    raw.metadata.cfa_pattern = XTRANS.into();
    raw.metadata.black_levels = vec![0.; 36];
    let prior = Field::sample(&raw, [1.; 3], false, None).unwrap();
    let stop = AtomicBool::new(true);
    assert!(Field::sample(&raw, [1.; 3], true, Some(&stop)).is_none());
    let current = Field::sample(&raw, [1.; 3], true, None).unwrap();
    assert!(!current.channels.is_empty());
    assert!(current.channels == prior.channels);
    assert!(current.values.iter().all(|&v| v > -0.14));
    for value in &mut raw.samples {
        if *value == 0 {
            *value = 16383;
        }
    }
    let replay = Field::sample(&raw, [1.; 3], true, None).unwrap();
    assert!(current.values == replay.values);
}
