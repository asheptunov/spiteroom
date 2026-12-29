use super::*;
use crate::test_support::plain_v2;
use crate::{
    color,
    render::{scene_tone::Anchors, tests::synth_raw, CpuRenderer},
    AdaptiveToneVersion as Rev, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams,
};

#[test]
fn same_sign_motion_is_ordered_and_joint_recovery_is_unchanged() {
    let mut raw = synth_raw(6, 6, 65535, [1.; 4], None, |_, _| 0);
    let edit = DevelopSettings::default();
    for (high, span, offset) in [
        (-7., 1., 0.),
        (-4., 4., 0.5),
        (-2., 6., 0.),
        (-0.4, 8., 1.),
        (0., 10., 0.),
    ] {
        raw.dng_baseline_ev = Some(offset);
        let a = Anchors::fit(vec![high - span, high, high], [1.; 3]);
        // Delta is the shift before applying guide strength. These samples
        // bracket its range, including both sides of a textured edge.
        for delta in [-0.26, 0., 0.26] {
            for other in [-100., -25., 0., 40., 100.] {
                for i in -110..=10 {
                    let ev = i as f32 * 0.1;
                    let gain = |h: f32, s: f32| {
                        let curve = a.curve(h, s).combined(&raw, &edit);
                        let [d, b] = Guide::strengths(curve, true);
                        let result = curve.gain_at(ev + d * delta, ev + b * delta);
                        if h * s <= 0. {
                            assert_eq!(result, curve.gain(ev + Guide::strength(curve) * delta));
                        }
                        result
                    };
                    let mut prev = [0., 0.];
                    for n in (-100..=100).step_by(4) {
                        let now = [gain(n as f32, other), gain(other, n as f32)];
                        if n as f32 * other < 0. {
                            continue;
                        }
                        for k in 0..2 {
                            assert!(now[k].is_finite() && now[k]+0.00001 >= prev[k],
                                "slider {k} at {n}, other {other}, high {high} span {span}, ev {ev}, shift {delta}: {prev:?} -> {now:?}");
                        }
                        prev = now;
                    }
                }
            }
        }
    }
}

#[test]
fn raising_shadows_leaves_bright_tiles_alone_with_positive_highlights() {
    let mut raw = synth_raw(192, 144, 16383, [1.; 4], None, |x, y| {
        let v = if x < 40 {
            0.003
        } else if x >= 152 {
            0.76
        } else if x % 8 < 4 && y % 8 < 4 {
            0.55
        } else {
            0.55 * (-0.52f32).exp2()
        };
        (16383. * v).round() as u16
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(100);
    let cpu = CpuRenderer::default();
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    edit.v2_minor = crate::V2Minor::V2_1;
    edit.set_adaptive_tone(true);
    edit.sharpen.amount = 0.;
    edit.color_nr = 0.;
    edit.highlights = 100.;
    assert_eq!(edit.adaptive_tone_version, Rev::LocalContrastV13);
    let mut observed = 0;
    for ds in [1, 2, 4] {
        let p = RenderParams {
            downsample: ds,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &p, &edit, None)
            .unwrap();
        let render = |e: &DevelopSettings| cpu.render_working(&head, &raw, e, None).unwrap();
        for profile in [Profile::Linear, Profile::Camera] {
            edit.set_profile(profile);
            edit.shadows = 0.;
            let reference = render(&edit);
            let mut old = edit.clone();
            old.adaptive_tone_version = Rev::LocalContrastV6;
            assert!(render(&old) == reference);
            old.shadows = 100.;
            let mut replay = DevelopSettings::from_json(&old.to_json().unwrap()).unwrap();
            replay.set_adaptive_tone(true);
            assert_eq!(old, replay);
            let earlier = render(&replay);
            for shadow in [1., 25., 50., 100.] {
                edit.shadows = shadow;
                let next = render(&edit);
                for y in 10 / ds..134 / ds {
                    let start = 4 * (y * next.width + 52 / ds);
                    let end = 4 * (y * next.width + 140 / ds);
                    assert_eq!(&reference.rgba[start..end], &next.rgba[start..end]);
                    observed += reference.rgba[start..end]
                        .iter()
                        .zip(&earlier.rgba[start..end])
                        .filter(|(a, b)| a.saturating_sub(**b) >= 2)
                        .count();
                }
            }
            let mut masked = edit.clone();
            let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                min: [0.; 2],
                max: [1.; 2],
                feather: 0.,
            });
            mask.adjustments.shadows = 100.;
            masked.shadows = 0.;
            masked.masks.push(mask);
            assert!(render(&masked) == render(&edit));
            assert!(render(&old) == earlier);
        }
    }
    assert!(observed > 0, "exercise the earlier reversal");
}
