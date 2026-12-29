//! Positive Vibrance at the fully saturated boundary and in local adjustments.
use super::tests::{synth_raw, XTRANS};
use super::*;
use crate::develop::{LocalAdjustments, MaskGeometry};
use crate::test_support::{plain_v2, saved_in_v2_0};

fn adjust(sat: f32, vib: f32, smooth: bool) -> ColorAdjust {
    ColorAdjust::from_sliders(
        sat,
        vib,
        1.,
        [1.; 4],
        ProcessVersion::V2,
        smooth,
        None,
        &Calibration::default(),
    )
    .unwrap()
}

fn adjust_linear(sat: f32, vib: f32, smooth: bool) -> ColorAdjust {
    ColorAdjust::from_sliders(
        sat,
        vib,
        1.,
        [1.; 4],
        ProcessVersion::V2,
        smooth,
        Some(color_adjust::Rule::V2_1),
        &Calibration::default(),
    )
    .unwrap()
}

#[test]
fn a_single_code_above_black_preserves_channel_order_and_avoids_a_color_jump() {
    let rgb = |g: f32| [1. / 255., g / 255., 221. / 255.];
    let as_codes = |a: &ColorAdjust, g| a.apply(rgb(g)).map(|v| (v * 255.).round() as u8);
    let old = adjust(0., 50., false);
    assert_eq!(as_codes(&old, 0.), [1, 0, 221]);
    assert_eq!(as_codes(&old, 1.), [0, 0, 241]);
    let new = adjust(0., 50., true);
    assert_eq!(as_codes(&new, 0.), [1, 0, 221]);
    assert!(as_codes(&new, 1.)[2].abs_diff(221) <= 1);
    for sat in [-100., -50., 0., 50., 100.] {
        for vib in [0.01, 50., 100.] {
            let a = adjust(sat, vib, true);
            for hi in [8u8, 32, 90, 128, 221, 255] {
                for mid in [1, hi / 2, hi] {
                    let apply = |lo: u8| a.apply([lo, mid, hi].map(|c| f32::from(c) / 255.));
                    let at_zero = apply(0);
                    let above = apply(1);
                    assert!(above[0] <= above[1] && above[1] <= above[2]);
                    for (x, y) in at_zero.into_iter().zip(above) {
                        assert!((x - y).abs() * 255. <= 8.);
                    }
                    if sat == -100. {
                        assert_eq!(above, [above[0]; 3]);
                    }
                }
            }
        }
    }
}

#[test]
fn the_join_is_continuous_and_only_affects_positive_vibrance() {
    let a = adjust(0., 100., true);
    let (k, _) = a.vibrance_knee.unwrap();
    assert_eq!(k, 0.32);
    assert_eq!(a.vibrance_coeff, adjust(0., 100., false).vibrance_coeff);
    let mid = adjust(0., 50., true);
    assert_eq!(mid.vibrance_knee.unwrap().0, 0.16);
    assert_eq!(
        mid.vibrance_coeff,
        adjust(0., 50. * (2. / 3.), false).vibrance_coeff
    );
    let weight = |r| a.vibrance_response(r);
    assert_eq!(weight(0.), 0.);
    assert_eq!(weight(1.), 1.);
    let h = 1e-4;
    assert!(((weight(k + h) - weight(k)) - (weight(k) - weight(k - h))).abs() / h < 0.01);
    for i in 1..=1000 {
        let x = i as f32 / 1000.;
        assert!(weight(x) >= weight(x - 0.001));
        if x >= k {
            assert_eq!(weight(x), x.powf(a.vibrance_weight));
        }
    }
    for v in [-100., -50., -0.01, 0.] {
        let old = adjust(65., v, false);
        let now = adjust(65., v, true);
        for c in [[0., 0.1, 0.8], [0.002, 0.8, 0.005], [0.35, 0.4, 0.5]] {
            assert_eq!(old.apply(c), now.apply(c));
        }
    }
}

#[test]
fn widening_the_transition_keeps_slider_strength_ordered() {
    for step in 0..=100 {
        let rest = step as f32 / 100.;
        let mut prior = 0.;
        for value in 1..=100 {
            let a = adjust(0., value as f32, true);
            let gain = a.vibrance_coeff * a.vibrance_response(rest);
            assert!(gain >= prior, "rest {rest} vibrance {value}");
            assert!(gain - prior <= 0.03);
            prior = gain;
        }
    }
}

#[test]
fn absent_flags_are_legacy_and_different_profiles_suspend_the_choice() {
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    edit.vibrance = 50.;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.vibrance = 50.;
    edit.masks.push(mask);
    let prior = serde_json::to_string(&edit).unwrap();
    assert!(!prior.contains("smooth_vibrance"));
    let mut selected: DevelopSettings = serde_json::from_str(&prior).unwrap();
    assert_eq!(selected, edit);
    selected.smooth_vibrance = true;
    selected.masks[0].adjustments.smooth_vibrance = true;
    let saved = serde_json::to_string(&selected).unwrap();
    assert_eq!(
        serde_json::from_str::<DevelopSettings>(&saved).unwrap(),
        selected
    );
    assert!(LocalAdjustments {
        smooth_vibrance: true,
        ..Default::default()
    }
    .is_identity());
    let enabled = |s: &DevelopSettings| {
        ColorAdjust::from_settings(s, 1., [1.; 4], &Calibration::default())
            .unwrap()
            .vibrance_knee
            .is_some()
    };
    assert!(!enabled(&edit));
    assert!(enabled(&selected));
    for profile in [
        Profile::Linear,
        Profile::Monochrome,
        Profile::Dcp(crate::dcp::ProfileId::from_sha256([3; 32])),
    ] {
        selected.set_profile(profile);
        assert!(!enabled(&selected));
    }
    selected.set_profile(Profile::Camera);
    assert!(enabled(&selected));
    selected.process_version = ProcessVersion::V1;
    assert!(!enabled(&selected));
}

#[test]
fn independent_mask_and_photo_choices_survive_preview_zoom_and_export() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let n = if pattern == "RGGB" { 2 } else { 6 };
        let mut raw = synth_raw(192, 120, 4095, [1.; 4], None, |x, y| {
            let level = match pattern.as_bytes()[y % n * n + x % n] {
                b'R' => 110,
                b'G' => 310,
                _ => 820,
            };
            level + (x * 2 + y) as u16
        });
        raw.metadata.cfa_pattern = pattern.into();
        raw.metadata.black_levels = vec![0.; n * n];
        raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
        let mut edit = DevelopSettings::default();
        saved_in_v2_0(&mut edit);
        edit.sharpen.amount = 0.;
        edit.color_nr = 0.;
        edit.vibrance = 40.;
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.25, 0.],
            max: [1.; 2],
            feather: 0.,
        });
        mask.opacity = 0.5;
        mask.adjustments.vibrance = 80.;
        edit.masks.push(mask);
        for downsample in [1, 2] {
            let params = RenderParams {
                downsample,
                region: None,
            };
            let head = cpu
                .working_image_for_settings(&raw, &params, &edit, None)
                .unwrap();
            let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            edit.smooth_vibrance = false;
            edit.masks[0].adjustments.smooth_vibrance = false;
            let legacy = render(&edit);
            edit.smooth_vibrance = true;
            let global = render(&edit);
            assert!(global != legacy);
            edit.masks[0].adjustments.smooth_vibrance = true;
            let both = render(&edit);
            assert!(both != global);
            assert!(both == cpu.render(&raw, &edit, &params).unwrap().image);
            for (a, b) in both
                .rgba
                .chunks_exact(both.width * 4)
                .zip(global.rgba.chunks_exact(global.width * 4))
            {
                assert_eq!(&a[..both.width / 2], &b[..both.width / 2]);
            }
            if downsample == 1 {
                let region = cpu
                    .render(&raw, &edit, &RenderParams::for_region(32, 32, 96, 48))
                    .unwrap()
                    .image;
                for (y, row) in region.rgba.chunks_exact(96 * 4).enumerate() {
                    let start = ((y + 32) * both.width + 32) * 4;
                    assert_eq!(row, &both.rgba[start..start + 96 * 4]);
                }
            }
        }
    }
}

#[test]
fn linear_color_preserves_luminance_gray_endpoint_and_skin_protection() {
    // Saturated red desaturated to -100 stays exact gray at linear Rec.709 luminance (~0.495 sRGB),
    // avoiding the ~-32 L* darkening of gamma-space luma interpolation.
    let sat_neg = adjust_linear(-100., 0., false);
    let red = [1.0, 0.0, 0.0];
    let gray = sat_neg.apply(red);
    assert_eq!(gray[0], gray[1]);
    assert_eq!(gray[1], gray[2]);
    let expected_y = color::srgb_gamma(0.2126);
    assert!((gray[0] - expected_y).abs() < 1e-5);
    // Negative Vibrance combined with Saturation -100 stays gray.
    assert_eq!(adjust_linear(-100., -100., false).apply(red), gray);
    // Negative Vibrance preserves chroma on saturated colors better than low-sat colors.
    let vib_neg = adjust_linear(0., -100., false);
    let sat_px = vib_neg.apply([0.9, 0.1, 0.1]);
    let muted_px = vib_neg.apply([0.6, 0.45, 0.45]);
    assert!(sat_px[0] - sat_px[1] > 0.15);
    assert!(muted_px[0] - muted_px[1] < 0.03);
    // Smooth Vibrance protects skin hue (~28 deg) relative to non-skin blue at the same saturation.
    let vib_pos = adjust_linear(0., 50., true);
    let skin_in = [0.75, 0.50, 0.30];
    let blue_in = [0.30, 0.50, 0.75];
    let skin_out = vib_pos.apply(skin_in);
    let blue_out = vib_pos.apply(blue_in);
    let skin_boost = (skin_out[0] - skin_out[2]) - (skin_in[0] - skin_in[2]);
    let blue_boost = (blue_out[2] - blue_out[0]) - (blue_in[2] - blue_in[0]);
    assert!(skin_boost > 0.0 && skin_boost < blue_boost * 0.75);
    // Smooth Vibrance limits single-code jump at [1, 0, 221] -> [1, 1, 221] and preserves order.
    let a = adjust_linear(0., 50., true);
    let p0 = a
        .apply([1. / 255., 0., 221. / 255.])
        .map(|v| (v * 255.).round() as u8);
    let p1 = a
        .apply([1. / 255., 1. / 255., 221. / 255.])
        .map(|v| (v * 255.).round() as u8);
    assert!(p1[0] <= p1[1] && p1[1] <= p1[2]);
    assert!(p1[2].abs_diff(p0[2]) <= 2);
}

#[test]
fn positive_vibrance_calms_red_pink_and_deep_shadow_neutrals() {
    let lin_chroma = |rgb: [f32; 3]| {
        let l = rgb.map(color::srgb_linearize);
        let y = 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2];
        ((l[0] - y).powi(2) + (l[1] - y).powi(2) + (l[2] - y).powi(2)).sqrt()
    };
    for smooth in [false, true] {
        let a = adjust_linear(0., 100., smooth);
        // Deep-shadow near-neutral pinkish fur/fabric should stay calm rather
        // than exploding into bright pink/red blotches (#631).
        let shadow_pink = [0.18, 0.14, 0.15];
        let shadow_ratio = lin_chroma(a.apply(shadow_pink)) / lin_chroma(shadow_pink);
        assert!(
            shadow_ratio > 1.05 && shadow_ratio < 1.65,
            "smooth={smooth} shadow_ratio={shadow_ratio}"
        );
        // Midtone rose-red near 350°..10° is also moderated across 0° symmetrically.
        let rose_neg = [0.55, 0.36, 0.39];
        let rose_pos = [0.55, 0.39, 0.36];
        let r_neg = lin_chroma(a.apply(rose_neg)) / lin_chroma(rose_neg);
        let r_pos = lin_chroma(a.apply(rose_pos)) / lin_chroma(rose_pos);
        assert!(r_neg < 1.95 && r_pos < 1.95, "r_neg={r_neg} r_pos={r_pos}");
        assert!((r_neg - r_pos).abs() < 0.08, "asymmetric across 0°");
        // Midtone cool muted blue still receives full Vibrance lift.
        let cool_muted = [0.38, 0.44, 0.54];
        let cool_ratio = lin_chroma(a.apply(cool_muted)) / lin_chroma(cool_muted);
        assert!(cool_ratio > 2.2, "smooth={smooth} cool_ratio={cool_ratio}");
        // Bright lit near-neutral tones taper below midtones of matching saturation (#649).
        let mid_pale = [0.42, 0.45, 0.49];
        let bright_pale = [0.78, 0.81, 0.84];
        let mid_ratio = lin_chroma(a.apply(mid_pale)) / lin_chroma(mid_pale);
        let bright_ratio = lin_chroma(a.apply(bright_pale)) / lin_chroma(bright_pale);
        assert!(
            bright_ratio > 1.3 && bright_ratio < mid_ratio * 0.88,
            "smooth={smooth} bright_ratio={bright_ratio} mid_ratio={mid_ratio}"
        );
    }
}
