use super::super::{
    tests::{synth_raw, XTRANS},
    CpuRenderer,
};
use crate::test_support::plain_v2;
use crate::{
    AdaptiveToneVersion as Rev, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams,
    Renderer,
};

fn mask(highlights: f32, shadows: f32, opacity: f32) -> Mask {
    let mut m = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    m.components[0].anchor = Some(Default::default());
    m.adjustments.highlights = highlights;
    m.adjustments.shadows = shadows;
    m.opacity = opacity;
    m
}

#[test]
fn covered_controls_share_the_global_curve_and_clip_only_after_summing() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let mut raw = synth_raw(360, 72, 65535, [1.; 4], None, |x, y| {
            let t = -12. + ((x + y % 3) / 6) as f32 * 0.22;
            (65535. * t.exp2()) as u16
        });
        if pattern == XTRANS {
            raw.metadata.cfa_pattern = XTRANS.into();
            raw.metadata.black_levels = vec![0.; 36];
        }
        let mut edit = DevelopSettings::default();
        plain_v2(&mut edit);
        // In V2.2 a mask is stronger. `scene_balance/tests.rs` covers it.
        edit.v2_minor = crate::V2Minor::V2_1;
        edit.set_adaptive_tone(true);
        assert_eq!(edit.adaptive_tone_version, Rev::LocalContrastV13);
        let mut old = edit.clone();
        old.adaptive_tone_version = Rev::LocalContrastV5;
        old.masks = vec![mask(100., 0., 1.), mask(-100., 0., 1.)];
        let mut saved = DevelopSettings::from_json(&old.to_json().unwrap()).unwrap();
        saved.set_adaptive_tone(true);
        assert_eq!(saved, old);
        let render =
            |e: &DevelopSettings| cpu.render(&raw, e, &RenderParams::full()).unwrap().image;
        assert!(render(&old) != render(&edit));
        saved.set_adaptive_tone(false);
        saved.set_adaptive_tone(true);
        assert!(render(&saved) == render(&edit));
        for (profile, wide) in [
            (Profile::Camera, false),
            (Profile::Linear, false),
            (Profile::Linear, true),
        ] {
            edit.set_profile(profile);
            if wide {
                assert!(edit.set_working_space(crate::color::WorkingSpace::LinearProPhoto));
            }
            for downsample in [1, 3] {
                let params = RenderParams {
                    downsample,
                    region: None,
                };
                let head = cpu
                    .working_image_for_settings(&raw, &params, &edit, None)
                    .unwrap();
                let render = |settings: &DevelopSettings| {
                    cpu.render_working(&head, &raw, settings, None).unwrap()
                };
                for (global, expected, masks) in [
                    (
                        (0., 0.),
                        (-100., 100.),
                        vec![mask(-100., 0., 1.), mask(0., 100., 1.)],
                    ),
                    (
                        (0., 0.),
                        (-50., 25.),
                        vec![mask(-100., 0., 0.5), mask(0., 100., 0.25)],
                    ),
                    (
                        (100., -50.),
                        (-100., 100.),
                        vec![mask(-100., 80., 1.), mask(-100., 90., 1.)],
                    ),
                    (
                        (-60., 40.),
                        (-80., 60.),
                        vec![mask(-100., 100., 1.), mask(80., -80., 1.)],
                    ),
                    (
                        (0., 0.),
                        (0., 0.),
                        vec![mask(100., -100., 1.), mask(-100., 100., 1.)],
                    ),
                    ((0., 0.), (50., -50.), vec![mask(100., -100., 0.5)]),
                ] {
                    let reference = DevelopSettings {
                        highlights: expected.0,
                        shadows: expected.1,
                        ..edit.clone()
                    };
                    let target = render(&reference);
                    let mut local = DevelopSettings {
                        highlights: global.0,
                        shadows: global.1,
                        masks,
                        ..edit.clone()
                    };
                    for _ in 0..2 {
                        assert!(
                            render(&local) == target,
                            "{pattern} {:?} {downsample} {global:?} {expected:?}",
                            edit.profile
                        );
                        local.masks.reverse();
                    }
                }
            }
        }
    }
}

#[test]
fn feathered_masks_blend_the_joint_and_individual_regions() {
    let (w, h) = (120, 48);
    let raw = synth_raw(w, h, 65535, [1.; 4], None, |x, _| {
        (65535. * ((x / 4) as f32 / 28.).powi(3)) as u16
    });
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    edit.set_adaptive_tone(true);
    edit.sharpen.amount = 0.;
    edit.color_nr = 0.;
    let cpu = CpuRenderer::default();
    let render = |s: &DevelopSettings| {
        cpu.render(&raw, s, &RenderParams::full())
            .unwrap()
            .image
            .rgba
    };
    let mut a = mask(-100., 0., 1.);
    let mut b = mask(0., 100., 1.);
    a.components[0].geometry = MaskGeometry::Linear {
        start: [0., 0.5],
        end: [1., 0.5],
    };
    b.components[0].geometry = MaskGeometry::Linear {
        start: [1., 0.5],
        end: [0., 0.5],
    };
    let coverage = |m: &Mask| crate::mask::coverage_in_frame(m, w, h, (w, h), Default::default());
    let (ca, cb) = (coverage(&a), coverage(&b));
    let global = |highlights, shadows| {
        render(&DevelopSettings {
            highlights,
            shadows,
            ..edit.clone()
        })
    };
    let none = global(0., 0.);
    let both = global(-100., 100.);
    let first = global(-100., 0.);
    let second = global(0., 100.);
    edit.masks = vec![a, b];
    let actual = render(&edit);
    edit.masks.reverse();
    assert!(actual == render(&edit));
    for i in 0..w * h {
        let shared = ca[i].min(cb[i]);
        let uncovered = 1. - ca[i].max(cb[i]);
        for k in i * 4..i * 4 + 3 {
            let expected = shared * f32::from(both[k])
                + uncovered * f32::from(none[k])
                + (ca[i] - shared) * f32::from(first[k])
                + (cb[i] - shared) * f32::from(second[k]);
            assert!((expected - f32::from(actual[k])).abs() <= 1.01, "{i} {k}");
        }
    }
}
