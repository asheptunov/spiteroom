use super::*;
use crate::{
    render::{scene_tone::Anchors, tests::synth_raw},
    AdaptiveToneVersion as Rev, CpuRenderer, RenderParams,
};

fn settings(revision: Rev) -> DevelopSettings {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.set_adaptive_tone(true);
    edit.adaptive_tone_version = revision;
    edit
}

// Hold the actual guide sample fixed across edits. Vary the surrounding level
// independently of the demosaiced pixel to cover both sides of a strong edge.
fn field(surround: f32) -> OnceLock<Arc<Field>> {
    OnceLock::from(Arc::new(Field {
        values: vec![surround; 4],
        channels: Vec::new(),
        width: 2,
        height: 2,
    }))
}

#[test]
fn only_conflicting_endpoints_move_and_the_full_backlit_lift_is_exact() {
    let mut raw = synth_raw(8, 8, 4096, [1.; 4], None, |_, _| 128);
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let anchors = Anchors::fit(vec![-6., -0.45, -0.45], [1.; 3]);
    let mut corrected = [0; 2];
    for file in [0., 0.2, 0.3, 2.] {
        raw.dng_baseline_ev = Some(file);
        for i in -100..=10 {
            let ev = i as f32 * 0.1;
            let sample = [ev.exp2(); 3];
            for neighbor in [-0.5, 0., 0.5] {
                let cache = field(ev + neighbor);
                let gains = |revision| {
                    let edit = settings(revision);
                    let full = anchors.curve(-100., 100.).combined(&raw, &edit);
                    let guide = Guide::prepare(&head, &raw, &cache, full, &edit, None).unwrap();
                    let at = |h, s| {
                        let c = full.with_controls(h, s, &raw, &edit);
                        guide.for_curve(c).apply(c, 2, 2, sample)[0]
                    };
                    [at(-100., 0.), at(-100., 100.), at(0., 100.)]
                };
                let [cut, joint, lift] = gains(Rev::LocalContrastV7);
                let [h, both, s] = gains(Rev::LocalContrastV8);
                assert!(h <= both + 1e-6 && both <= s + 1e-6);
                if file == 2. {
                    assert_eq!(both, joint);
                    assert!((h - cut.min(joint)).abs() <= 1e-6);
                    assert!((s - lift.max(joint)).abs() <= 1e-6);
                }
                if joint >= cut {
                    assert_eq!(cut, h);
                }
                if joint <= lift {
                    assert_eq!(lift, s);
                }
                corrected[0] += usize::from(h != cut);
                corrected[1] += usize::from(s != lift);
            }
        }
    }
    assert!(corrected.iter().all(|&n| n > 0));
}

#[test]
fn either_slider_can_cross_zero_and_opacity_can_scale_both() {
    let mut raw = synth_raw(8, 8, 4096, [1.; 4], None, |_, _| 128);
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let mut old_reversals = 0;
    for (low, high, file) in [
        (-9., -5., 0.),
        (-7., -1., 0.),
        (-7., -1., 2.),
        (-7.2, -1.7, 0.),
        (-6., -0.45, 2.),
        (-6., -0.45, 0.25),
        (-11., -5., 5.),
        // One-stop scene just above and below the single-control shortcut
        // (0.51 and 0.50 stops of room give joint strengths 0.388 and 0.376).
        (-6., -5., 4.49),
        (-6., -5., 4.50),
    ] {
        raw.dng_baseline_ev = Some(file);
        let anchors = Anchors::fit(vec![low, high, high], [1.; 3]);
        for ev in [-10f32, -8.5, -6.7, -6.14, -6., -4., -2., -1., -0.2] {
            for neighbor in [-0.5, -0.46, 0., 0.46, 0.5] {
                let cache = field(ev + neighbor);
                for revision in [
                    Rev::LocalContrastV7,
                    Rev::FixedRecovery,
                    Rev::LocalContrastV8,
                    Rev::FixedRecoveryV8,
                    Rev::LocalContrastV9,
                    Rev::FixedRecoveryV9,
                    Rev::LocalContrastV10,
                    Rev::FixedRecoveryV10,
                    Rev::LocalContrastV11,
                    Rev::FixedRecoveryV11,
                    Rev::LocalContrastV12,
                    Rev::FixedRecoveryV12,
                    Rev::LocalContrastV13,
                    Rev::FixedRecoveryV13,
                ] {
                    let edit = settings(revision);
                    let full = anchors.curve(-100., 100.).combined(&raw, &edit);
                    let g = Guide::prepare(&head, &raw, &cache, full, &edit, None).unwrap();
                    let gain = |h, s| {
                        let c = full.with_controls(h, s, &raw, &edit);
                        g.for_curve(c).apply(c, 2, 2, [ev.exp2(); 3])[0].log2() - ev
                    };
                    if !revision.ordered_recovery() {
                        old_reversals += usize::from(gain(-50., 21.) > gain(-100., 42.) + 0.005);
                        continue;
                    }
                    for other in [-100., -45., 0., 42., 100.] {
                        let mut prev = [gain(-100., other), gain(other, -100.)];
                        for i in -99..=100 {
                            let t = i as f32;
                            let next = [gain(t, other), gain(other, t)];
                            assert!(next[0] + 1e-5 >= prev[0] && next[1] + 1e-5 >= prev[1]);
                            prev = next;
                        }
                    }
                    for (h, s) in [(-100., 100.), (-100., 42.), (-60., 100.)] {
                        let direction = gain(h, s).signum();
                        let mut prev = 0.;
                        for i in 1..=100 {
                            let opacity = i as f32 * 0.01;
                            let next = gain(h * opacity, s * opacity);
                            assert!((next - prev) * direction >= -1e-5);
                            prev = next;
                        }
                    }
                }
            }
        }
    }
    assert!(old_reversals >= 2);
}

#[test]
fn signed_pixels_remain_ordered_with_a_fixed_neighborhood() {
    let mut raw = synth_raw(8, 8, 4096, [1.; 4], None, |_, _| 128);
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for edit in [
        settings(Rev::LocalContrastV8),
        settings(Rev::LocalContrastV13),
    ] {
        for file in [0., 0.25, 2., 5.] {
            raw.dng_baseline_ev = Some(file);
            for high in [-8., -5., -2., -0.45] {
                let anchors = Anchors::fit(vec![high - 6., high, high], [1.; 3]);
                for (h, s) in [
                    (-100., 100.),
                    (-80., 80.),
                    (-42., 100.),
                    (-20., 65.),
                    (-100., 42.),
                    (0., 100.),
                    (-100., 0.),
                ] {
                    let c = anchors.curve(h, s).combined(&raw, &edit);
                    for surround in [high, high - 2., high - 5.] {
                        let cache = field(surround);
                        let g = Guide::prepare(&head, &raw, &cache, c, &edit, None).unwrap();
                        assert_eq!(g.apply(c, 1, 1, [0.; 3]), [0.; 3]);
                        let mut last = 0.;
                        for t in -1500..100 {
                            let v = (t as f32 * 0.01).exp2();
                            let [r, g, b] = g.apply(c, 1, 1, [v, 0.5 * v, -0.25 * v]);
                            assert!(r.is_finite() && r > last);
                            assert_eq!((2. * g, -4. * b), (r, r));
                            last = r;
                        }
                    }
                }
            }
        }
    }
}
