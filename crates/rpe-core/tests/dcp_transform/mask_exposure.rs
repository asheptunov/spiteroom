//! Local Exposure must see the same unclipped scene as global Exposure.
use super::{
    chart, renderer, DecodedRaw, DevelopSettings, Mask, MaskGeometry, Profile, RenderParams,
    Renderer,
};
use rpe_core::{
    color, render::viewport, AdaptiveToneVersion as Rev, RangeChannel, RangeMask, RenderedImage,
};

fn ramp() -> DecodedRaw {
    let mut raw = chart();
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    for row in raw.samples.chunks_exact_mut(raw.width) {
        for (x, sample) in row.iter_mut().enumerate() {
            *sample = [256, 4096, 8192, 12288][x / 80];
        }
    }
    raw
}

fn mask(exposure: f32, highlights: f32, opacity: f32) -> Mask {
    let mut m = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    m.adjustments.exposure = exposure;
    m.adjustments.highlights = highlights;
    m.opacity = opacity;
    m
}

fn centers(image: &RenderedImage) -> [u8; 4] {
    [40, 120, 200, 280].map(|x| image.rgba[4 * (image.width * 64 + x)])
}

#[test]
fn counteracting_exposures_keep_highlight_separation_only_on_new_opt_ins() {
    let raw = ramp();
    let (cpu, mut base) = renderer(&raw, true);
    base.set_adaptive_tone(true);
    base.set_profile(Profile::Linear);
    base.exposure = 0.;
    let render = |e: &DevelopSettings| cpu.render(&raw, e, &RenderParams::full()).unwrap().image;
    for (prior, fixed) in [(Rev::LocalContrastV9, false), (Rev::FixedRecoveryV9, true)] {
        assert!(base.set_fixed_recovery(fixed));
        for (h, prior_steps) in [
            (0., [34, 99, 99, 99]),
            (-50., [34, 99, 99, 99]),
            (-100., [34, 98, 99, 99]),
        ] {
            base.highlights = h;
            let expected = render(&base);
            let steps = centers(&expected);
            assert!(steps.windows(2).all(|pair| pair[0] < pair[1]), "{steps:?}");
            let mut local = DevelopSettings {
                exposure: 3.,
                masks: vec![mask(-3., 0., 1.)],
                ..base.clone()
            };
            assert!(render(&local) == expected);
            local.adaptive_tone_version = prior;
            let mut old = DevelopSettings::from_json(&local.to_json().unwrap()).unwrap();
            old.set_adaptive_tone(true);
            assert_eq!(old.adaptive_tone_version, prior);
            assert_eq!(centers(&render(&old)), prior_steps);
            old.set_adaptive_tone(false);
            old.set_adaptive_tone(true);
            assert!(old.set_fixed_recovery(fixed));
            assert!(render(&old) == expected);
        }
    }
}

#[test]
fn signed_masks_match_the_same_stops_and_highlights_before_each_profile() {
    let mut raw = chart();
    raw.dng_baseline_ev = Some(-0.375);
    let (cpu, mut edit) = renderer(&raw, true);
    edit.set_adaptive_tone(true);
    let dcp = edit.profile;
    for (profile, camera_tone) in [
        (Profile::Camera, false),
        (Profile::Linear, false),
        (Profile::Monochrome, false),
        (dcp, true),
        (dcp, false),
    ] {
        edit.set_profile(profile);
        edit.dcp_camera_tone = camera_tone;
        for params in [RenderParams::full(), RenderParams::for_max_dim(&raw, 80)] {
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let draw = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            for (ev, h, target) in [
                (3., 0., 0.),
                (-3., -75., 0.),
                (3., -100., 0.25),
                (-2., 50., -0.5),
            ] {
                let delta = target - ev;
                let reference = DevelopSettings {
                    exposure: target,
                    highlights: h,
                    ..edit.clone()
                };
                let expected = cpu.render(&raw, &reference, &params).unwrap().image;
                let mut local = DevelopSettings {
                    exposure: ev,
                    masks: vec![mask(delta, h, 1.)],
                    ..edit.clone()
                };
                assert!(
                    draw(&local) == expected,
                    "{profile:?} {camera_tone} {ev} {h}"
                );
                local.masks = vec![mask(delta, h, 0.5), mask(delta * 0.5, h * 0.5, 1.)];
                assert!(draw(&local) == expected, "overlap {profile:?} {ev} {h}");
                local.masks.reverse();
                assert!(draw(&local) == expected);
            }
        }
    }
}

#[test]
fn feather_blends_rendered_endpoints_and_wide_keeps_its_own_gain_order() {
    let raw = chart();
    let (cpu, mut edit) = renderer(&raw, true);
    edit.set_adaptive_tone(true);
    edit.exposure = 2.;
    let mut feather = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.25, 0.5],
        end: [0.75, 0.5],
    });
    feather.adjustments.exposure = -2.;
    feather.adjustments.highlights = -80.;
    let params = RenderParams::full();
    for profile in [edit.profile, Profile::Camera, Profile::Linear] {
        edit.set_profile(profile);
        let head = cpu
            .working_image_for_settings(&raw, &params, &edit, None)
            .unwrap();
        let draw = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let mut local = DevelopSettings {
            masks: vec![feather.clone()],
            ..edit.clone()
        };
        let a = draw(&edit);
        let b = draw(&DevelopSettings {
            exposure: 0.,
            highlights: -80.,
            ..edit.clone()
        });
        let c = draw(&local);
        let coverage = cpu
            .render_mask_coverage(&head, &raw, &local, &feather, None)
            .unwrap()
            .coverage;
        assert!(a != b && coverage.iter().any(|v| (0.2..0.8).contains(v)));
        for (i, &v) in c.rgba.iter().enumerate() {
            let alpha = coverage[i / 4];
            let blend = f32::from(a.rgba[i]) * (1. - alpha) + f32::from(b.rgba[i]) * alpha;
            assert!(
                v.abs_diff(blend.round() as u8) <= 1,
                "{profile:?} {i} {v} vs {blend}"
            );
        }
        let mut opposite = feather.clone();
        opposite.adjustments.exposure = 2.;
        opposite.adjustments.highlights = 80.;
        local.masks.push(opposite);
        assert!(draw(&local) == a);
        local.masks.pop();
        if profile == Profile::Linear {
            assert!(local.set_working_space(color::WorkingSpace::LinearProPhoto));
            let wide = draw(&local);
            local.adaptive_tone_version = Rev::LocalContrastV9;
            assert!(draw(&local) == wide);
        }
    }
}

#[test]
fn luminance_selection_stays_on_global_pixels_when_local_ev_brings_them_below_threshold() {
    let raw = ramp();
    let (cpu, mut edit) = renderer(&raw, true);
    edit.set_profile(Profile::Linear);
    edit.set_adaptive_tone(true);
    edit.exposure = 3.;
    let mut m = mask(-3., 0., 1.);
    m.components[0].range = Some(RangeMask {
        channel: RangeChannel::Luminance,
        low: 0.85,
        high: 1.,
        feather: 0.,
    });
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
        .unwrap();
    let draw = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let coverage = |s: &DevelopSettings| {
        cpu.render_mask_coverage(&head, &raw, s, &m, None)
            .unwrap()
            .coverage
    };
    let before = coverage(&edit);
    let lifted = centers(&draw(&edit));
    let reference = DevelopSettings {
        exposure: 0.,
        ..edit.clone()
    };
    let neutral = centers(&draw(&reference));
    assert!(before != coverage(&reference));
    edit.masks.push(m.clone());
    assert!(before == coverage(&edit));
    assert_eq!(
        centers(&draw(&edit)),
        [lifted[0], neutral[1], neutral[2], neutral[3]]
    );
}

#[test]
fn manual_noise_and_local_exposure_match_fit_native_zoom_and_export() {
    let mut raw = ramp();
    for (i, p) in raw.samples.iter_mut().enumerate() {
        *p += ((i * 97 % 23) * 7) as u16;
    }
    let (cpu, mut edit) = renderer(&raw, true);
    edit.set_adaptive_tone(true);
    edit.exposure = 3.;
    edit.color_nr = 35.;
    edit.luma_nr = 45.;
    edit.set_edge_demosaic(true);
    let mut local = mask(-3., -75., 1.);
    local.adjustments.noise = 55.;
    edit.masks.push(local);
    let window = (123, 43, 94, 41);
    for profile in [edit.profile, Profile::Camera, Profile::Linear] {
        edit.set_profile(profile);
        let mut reference = edit.clone();
        reference.exposure = 0.;
        reference.highlights = -75.;
        reference.masks[0].adjustments.exposure = 0.;
        reference.masks[0].adjustments.highlights = 0.;
        for params in [RenderParams::full(), RenderParams::for_max_dim(&raw, 80)] {
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let expected = cpu.render(&raw, &reference, &params).unwrap().image;
            let preview = cpu.render_working(&head, &raw, &edit, None).unwrap();
            assert!(preview == expected);
            assert!(cpu.render(&raw, &edit, &params).unwrap().image == expected);
            if params.downsample != 1 {
                continue;
            }
            let p = viewport::params(&raw, &edit, window).unwrap();
            let patch = cpu
                .working_image_for_settings(&raw, &p, &edit, None)
                .unwrap();
            let zoom = viewport::render_checked(&cpu, &patch, &raw, &edit, window, None)
                .unwrap()
                .unwrap();
            for (row, bytes) in zoom.rgba.chunks_exact(4 * window.2).enumerate() {
                let i = 4 * ((window.1 + row) * expected.width + window.0);
                assert!(
                    bytes == &expected.rgba[i..i + bytes.len()],
                    "{profile:?} row {row}"
                );
            }
        }
    }
}
