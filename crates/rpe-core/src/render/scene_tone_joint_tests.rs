use super::*;
use crate::test_support::plain_v2;
use crate::{
    render::tests::synth_raw, AdaptiveToneVersion as Revision, Mask, MaskGeometry, RenderParams,
    Renderer,
};

fn anchors() -> Anchors {
    Anchors::fit((0..=100).map(|i| -10. + i as f32 * 0.1).collect(), [1.; 3])
}

#[test]
fn opposing_adjustments_leave_the_bottom_of_the_toe_and_true_black_intact() {
    let a = anchors();
    let old = a.curve(-100., 100.);
    let raw = synth_raw(6, 6, 65535, [1.; 4], None, |_, _| 0);
    let new = old.combined(&raw, &DevelopSettings::default());
    assert!(new.gain(a.low) < old.gain(a.low));
    assert!(new.gain(a.high) > old.gain(a.high));
    assert_eq!(new.apply([0.; 3]), [0.; 3]);
    for i in 0..=40 {
        let ev = old.toe_end - 2.5 - i as f32 * 0.1;
        let gain = new.gain(ev);
        assert!((gain - old.gain(ev)).abs() < 0.00001);
        let v = ev.exp2();
        let [r, g, b] = new.apply([v, 0.5 * v, -0.25 * v]);
        assert!(r > v);
        assert_eq!((2. * g, -4. * b), (r, r));
    }
}

#[test]
fn joint_sweep_and_each_control_with_the_other_fixed_keep_direction() {
    let raw = synth_raw(6, 6, 65535, [1.; 4], None, |_, _| 0);
    let settings = DevelopSettings::default();
    for high in [-6., -2., -0.6, 0.] {
        for span in [1., 4., 6., 10.] {
            let a = Anchors::fit(vec![high - span, high, high], [1.; 3]);
            for i in -160..=20 {
                let ev = i as f32 / 10.;
                let gain = |h, s| a.curve(h, s).combined(&raw, &settings).gain(ev);
                for other in [0., 25., 50., 75., 100.] {
                    let mut last = [gain(-other, 0.), gain(0., other), 1.];
                    let direction = (gain(-100., 100.) - 1.).signum();
                    for t in 1..=100 {
                        let t = t as f32;
                        let now = [gain(-other, t), gain(-t, other), gain(-t, t)];
                        assert!(now[0] >= last[0] - 0.00001);
                        assert!(now[1] <= last[1] + 0.00001);
                        assert!((now[2] - last[2]) * direction >= -0.00001);
                        last = now;
                    }
                }
            }
        }
    }
}

#[test]
fn new_enable_changes_only_opposing_controls_including_split_mask_edits() {
    let cpu = CpuRenderer::default();
    let raw = synth_raw(360, 60, 65535, [1.; 4], None, |x, _| {
        let ev = -13. + (x / 6) as f32 * 0.21;
        (65535. * ev.exp2()).round() as u16
    });
    let mut saved = DevelopSettings::default();
    plain_v2(&mut saved);
    saved.v2_minor = crate::V2Minor::V2_1;
    saved.set_adaptive_tone(true);
    saved.adaptive_tone_version = Revision::LocalContrastV3;
    saved.highlights = -100.;
    saved.shadows = 100.;
    let mut current = DevelopSettings::from_json(&saved.to_json().unwrap()).unwrap();
    current.set_adaptive_tone(true);
    assert_eq!(current, saved);
    current.set_adaptive_tone(false);
    current.set_adaptive_tone(true);
    assert_eq!(current.adaptive_tone_version, Revision::LocalContrastV13);
    // This regression compares the original joint response with its predecessor.
    current.adaptive_tone_version = Revision::LocalContrastV6;

    for downsample in [1, 3, 6] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &params, &current, None)
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let reference = cpu.render(&raw, &saved, &params).unwrap().image;
        let new = render(&current);
        let mut joint = current.clone();
        joint.adaptive_tone_version = Revision::LocalContrastV4;
        assert_eq!(render(&joint), new);
        assert!(new != reference);
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.shadows = current.shadows;
        let split = DevelopSettings {
            shadows: 0.,
            masks: vec![mask],
            ..current.clone()
        };
        assert_eq!(render(&split), new);
        assert_eq!(render(&saved), reference);
        for (h, s) in [
            (-100., 0.),
            (0., 100.),
            (-50., -50.),
            (75., 75.),
            (80., -90.),
        ] {
            let mut single = current.clone();
            single.highlights = h;
            single.shadows = s;
            let expected = render(&single);
            single.adaptive_tone_version = Revision::LocalContrastV3;
            assert_eq!(render(&single), expected);
        }
    }
}

#[test]
fn a_backlit_subject_keeps_its_lift_as_file_gain_uses_up_the_headroom() {
    let mut raw = synth_raw(360, 60, 65535, [1.; 4], None, |x, _| {
        if x < 96 {
            1024
        } else {
            48000
        }
    });
    let cpu = CpuRenderer::default();
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    edit.v2_minor = crate::V2Minor::V2_1;
    edit.set_adaptive_tone(true);
    assert_eq!(edit.adaptive_tone_version, Revision::LocalContrastV13);
    edit.highlights = -100.;
    edit.shadows = 100.;
    let a = anchors();
    let full = a.curve(edit.highlights, edit.shadows);
    let mut last = 1.;
    for i in -20..=20 {
        raw.dng_baseline_ev = Some(i as f32 * 0.1);
        let curve = full.combined(&raw, &edit);
        assert!(curve.joint <= last && last - curve.joint <= 0.125);
        assert!(curve.lift <= full.lift);
        last = curve.joint;
    }
    assert_eq!(full.combined(&raw, &edit), full);
    edit.exposure = -2.;
    for profile in [crate::Profile::Camera, crate::Profile::Monochrome] {
        edit.profile = profile;
        assert_eq!(full.combined(&raw, &edit), full);
        for downsample in [1, 3, 6] {
            let params = RenderParams {
                downsample,
                region: None,
            };
            let prior = DevelopSettings {
                adaptive_tone_version: Revision::LocalContrastV3,
                ..edit.clone()
            };
            let new = cpu.render(&raw, &edit, &params).unwrap().image;
            assert_eq!(new, cpu.render(&raw, &prior, &params).unwrap().image);
        }
    }
    edit.profile = crate::Profile::Linear;
    let linear = full.combined(&raw, &edit);
    assert_ne!(linear, full);
    raw.dng_baseline_ev = None;
    assert_eq!(full.combined(&raw, &edit), linear);
    edit.profile = crate::Profile::Camera;
    raw.dng_baseline_ev = Some(f32::INFINITY);
    assert_eq!(full.combined(&raw, &edit), linear);
}
