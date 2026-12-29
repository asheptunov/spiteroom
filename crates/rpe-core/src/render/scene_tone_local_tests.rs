use super::*;
use crate::test_support::plain_v2;
use crate::{
    render::{
        scene_tone::{preview, Anchors},
        tests::synth_raw,
    },
    AdaptiveToneVersion, CpuRenderer, DevelopSettings, Mask, MaskGeometry, ProcessVersion,
    RenderParams, Renderer, Sharpen,
};

fn settings() -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        // V2.2 has its own model in `scene_balance.rs`.
        v2_minor: crate::V2Minor::V2_1,
        color_nr: 0.,
        shadows: 100.,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

// Stripes around -5 EV with a dark and a bright surround.
fn stripes() -> DecodedRaw {
    synth_raw(512, 64, 65535, [1.; 4], None, |x, _| match x {
        0..=95 => 256,
        416.. => 46000,
        _ if x % 8 < 4 => 1850,
        _ => 2250,
    })
}

#[test]
fn pre_versioned_edits_remain_pointwise_until_a_new_enable() {
    let raw = stripes();
    let cpu = CpuRenderer::default();
    let params = RenderParams {
        downsample: 2,
        region: None,
    };
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap().rgba;
    let legacy = DevelopSettings {
        adaptive_tone: true,
        ..settings()
    };
    let saved = legacy.to_json().unwrap();
    assert!(!saved.contains("adaptive_tone_version"));
    let mut edit = DevelopSettings::from_json(&saved).unwrap();
    edit.set_adaptive_tone(true);
    assert_eq!(edit.to_json().unwrap(), saved);
    for exposure in [0., 0.45] {
        edit.exposure = exposure;
        // Independent pointwise reference on a coarse head before the
        // rest of the pipeline runs. No noise reduction or reconstruction.
        assert_eq!(
            render(&edit),
            preview(&cpu, &head, &raw, &edit).unwrap().rgba
        );
    }
    let old = render(&edit);
    edit.set_adaptive_tone(false);
    edit.set_adaptive_tone(true);
    assert!(edit.uses_local_tone());
    let new = render(&edit);
    let contrast = |rgba: &[u8]| rgba[4 * 122].abs_diff(rgba[4 * 120]);
    assert!(contrast(&new) > contrast(&old));
    let again = DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap();
    assert_eq!(render(&again), new);
    edit.set_adaptive_tone(false);
    assert_eq!(edit.adaptive_tone_version, AdaptiveToneVersion::Global);
    edit.set_adaptive_tone(true);
    edit.reset();
    assert_eq!(edit, crate::develop::reset_defaults(&legacy));
    assert_eq!(
        edit.adaptive_tone_version,
        AdaptiveToneVersion::FixedRecoveryV13
    );
}

#[test]
fn invalid_tone_revision_fails_on_load_and_save() {
    let mut edit = DevelopSettings::default();
    edit.set_adaptive_tone(true);
    assert_eq!(edit, DevelopSettings::default());
    plain_v2(&mut edit);
    edit.set_adaptive_tone(true);
    let json = edit.to_json().unwrap();
    assert!(DevelopSettings::from_json(&json.replace("local_contrast", "future")).is_err());
    for (process_version, adaptive_tone) in
        [(ProcessVersion::V1, true), (ProcessVersion::V2, false)]
    {
        let invalid = DevelopSettings {
            process_version,
            adaptive_tone,
            ..edit.clone()
        };
        assert!(invalid.to_json().is_err());
        assert!(DevelopSettings::from_json(&serde_json::to_string(&invalid).unwrap()).is_err());
    }
}

#[test]
fn whole_mask_matches_global_at_every_scale_and_export() {
    let raw = stripes();
    let cpu = CpuRenderer::default();
    for downsample in [1, 2, 4] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let head = cpu.working_image(&raw, &params, None).unwrap();
        for (highlights, shadows) in [(-100., 100.), (50., 100.), (-50., -100.), (100., -100.)] {
            let mut global = DevelopSettings {
                highlights,
                shadows,
                exposure: 0.25,
                ..settings()
            };
            global.set_adaptive_tone(true);
            let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                min: [0.; 2],
                max: [1.; 2],
                feather: 0.,
            });
            mask.adjustments.highlights = highlights;
            mask.adjustments.shadows = shadows;
            let masked = DevelopSettings {
                highlights: 0.,
                shadows: 0.,
                masks: vec![mask],
                ..global.clone()
            };
            let expected = cpu.render(&raw, &global, &params).unwrap().image;
            let actual = cpu.render_working(&head, &raw, &masked, None).unwrap();
            assert!(
                actual.rgba == expected.rgba,
                "scale {downsample} highlights {highlights} shadows {shadows}"
            );
            if highlights >= 0. && shadows <= 0. {
                // Compare just the tone response. V5 changes Camera clipping
                // independently of the scene gain, even with no recovery.
                let render =
                    |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
                global.adaptive_tone_version = AdaptiveToneVersion::LocalContrastV4;
                let previous = render(&global);
                global.adaptive_tone_version = AdaptiveToneVersion::Global;
                assert!(render(&global) == previous);
                global.smooth_camera_highlights = true;
                assert!(render(&global) == expected);
            }
        }
    }
}

#[test]
fn fixed_neighborhood_is_monotone_with_both_signs_and_preserves_channel_ratios() {
    let raw = stripes();
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let cache = OnceLock::new();
    for top in [-8., -4., -2., 0.] {
        for span in 0..=8 {
            let anchors = Anchors::fit(vec![top - span as f32, top, top], [1.; 3]);
            for (h, s) in [
                (-100., 100.),
                (-100., 50.),
                (100., 100.),
                (-100., -100.),
                (0., 100.),
            ] {
                let curve = anchors.curve(h, s);
                for curve in [curve, curve.combined(&raw, &settings())] {
                    let guide =
                        Guide::prepare(&head, &raw, &cache, curve, &settings(), None).unwrap();
                    assert_eq!(guide.apply(curve, 100, 8, [0.; 3]), [0.; 3]);
                    for x in [30, 100, 450] {
                        let mut prev = 0.;
                        for i in -1600..=300 {
                            let value = (i as f32 / 100.).exp2();
                            let [r, g, b] =
                                guide.apply(curve, x, 8, [value, 0.5 * value, -0.25 * value]);
                            assert!(r.is_finite() && r > prev);
                            assert_eq!(r, 2. * g);
                            assert_eq!(r, -4. * b);
                            prev = r;
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn recovery_bounds_halos_across_subtle_and_hard_edges() {
    let (w, h) = (4096usize, 320usize);
    let ev = [-9., -7.5, -6., -5., -4., -3., -2., -1.2];
    let delta = [0.25, 0.5, 1., 2.];
    let mut raw = synth_raw(w, h, 65535, [1.; 4], None, |x, y| {
        let level: f32 = if x < 512 {
            -9.
        } else if x >= 3584 {
            -0.3
        } else {
            let i = (x - 512) / 384;
            let j = (x - 512) % 384;
            ev[i]
                + if j < 192 + (y / 80) * 3 {
                    0.
                } else {
                    delta[y / 80]
                }
        };
        (level.exp2() * 65535.).round().clamp(0., 65535.) as u16
    });
    raw.metadata.color_matrix = crate::color::invert3(&crate::color::SRGB_TO_XYZ_D65).unwrap();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for (highlights, shadows) in [
        (-100., 0.),
        (100., 0.),
        (0., 100.),
        (0., -100.),
        (-100., 100.),
        (100., -100.),
        (100., 100.),
        (-100., -100.),
    ] {
        let mut s = DevelopSettings {
            highlights,
            shadows,
            ..settings()
        };
        s.set_adaptive_tone(true);
        let frame = cpu.render_working(&head, &raw, &s, None).unwrap();
        for j in 0..4 {
            let point = |x: usize| frame.rgba[4 * ((j * 80 + 40) * w + x)] as i32;
            for i in 0..8 {
                let middle = 512 + i * 384 + 192 + j * 3;
                let l = point(middle - 75);
                let r = point(middle + 75);
                // Exclude the two pixels nearest the mosaic edge.
                for k in 3..60 {
                    let over = (l - point(middle - k)).max(point(middle + k) - r);
                    assert!(over <= 3, "{highlights} {shadows} band {i} row {j}: {over}");
                }
            }
        }
    }
}
