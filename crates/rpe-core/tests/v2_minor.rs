//! Every V2 edit keeps the V2 version it was made with. `v2_reference.rs`
//! checks the pixels of V2.0. This checks when an edit changes version, and
//! that no cache shares results between versions.
use rpe_core::{
    color,
    develop::{reset_defaults, set_ai_denoise, uses_v2_0},
    CpuRenderer, DecodedRaw, DevelopSettings, Mask, MaskGeometry, RenderParams, Renderer, V2Minor,
};

const W: usize = 192;
const H: usize = 144;
const XTRANS: &str = "GBGGRGRGRBGBGBGGRGGRGGBGBGBRGRGRGGBG";

fn photo(cfa: &str) -> DecodedRaw {
    let blacks = vec![64.; cfa.len()];
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Version","orientation":"Normal","width":W,"height":H,
        "cfa_pattern":cfa,"bits_per_sample":12,"white_level":4095,"iso":3200,
        "black_levels":blacks,"wb_coeffs":[2.0,1.0,1.6,1.0],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..W * H)
        .map(|i| {
            let (x, y) = (i % W, i / W);
            let noise = (x * 7919 + y * 104_729 + x * y * 31) % 211;
            let light = if x + y / 2 > 120 { 900 } else { 180 };
            (64 + light + noise + 60 * (x / 3 % 2)) as u16
        })
        .collect();
    DecodedRaw {
        metadata,
        width: W,
        height: H,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

/// The same edit in both versions, with every step that differs switched on.
fn both() -> [DevelopSettings; 2] {
    let mut latest = DevelopSettings::default();
    latest.upgrade_process();
    latest.color_nr = 60.;
    latest.luma_nr = 70.;
    latest.sharpen.amount = 80.;
    latest.float_sharpen = true;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.2; 2],
        max: [0.7; 2],
        feather: 0.1,
    });
    mask.adjustments.noise = 80.;
    mask.adjustments.blend_noise = true;
    mask.adjustments.sharpness = 40.;
    latest.masks.push(mask);
    let mut first = latest.clone();
    first.v2_minor = V2Minor::V2_0;
    [first, latest]
}

#[test]
fn an_edit_without_a_number_is_v2_0_and_a_new_one_gets_the_latest() {
    let [_, latest] = both();
    let mut saved: serde_json::Value = serde_json::from_str(&latest.to_json().unwrap()).unwrap();
    assert!(saved.as_object_mut().unwrap().remove("v2_minor").is_some());
    let old = DevelopSettings::from_json(&saved.to_string()).unwrap();
    assert!(uses_v2_0(&old));
    assert!(!old.to_json().unwrap().contains("v2_minor"));

    let mut new = DevelopSettings::default();
    assert!(!uses_v2_0(&new) && !new.to_json().unwrap().contains("v2_minor"));
    assert!(new.upgrade_process());
    assert_eq!(new.v2_minor, V2Minor::LATEST);
    let json = new.to_json().unwrap();
    assert!(json.contains(r#""v2_minor":2"#));
    assert_eq!(DevelopSettings::from_json(&json).unwrap(), new);
    // Never render an edit from a newer app with the wrong version.
    let newer = json.replace(r#""v2_minor":2"#, r#""v2_minor":3"#);
    let error = DevelopSettings::from_json(&newer).unwrap_err().to_string();
    assert!(error.contains("V2.3"), "{error}");
}

#[test]
fn changing_or_resetting_an_edit_keeps_its_version() {
    let [mut old, _] = both();
    assert!(!old.upgrade_process());
    for name in ["color_nr", "luma_nr", "luma_detail", "luma_contrast"] {
        old.set_slider(name, 55.);
    }
    old.mark_color_nr_edit();
    old.mark_luma_nr_edit();
    rpe_core::develop::use_current_noise_filters(&mut old);
    old.set_edge_demosaic(true);
    old.dcp_camera_tone = true;
    assert!(uses_v2_0(&old));
    assert!(!rpe_core::develop::uses_scene_camera_tone(&old));
    assert!(uses_v2_0(&reset_defaults(&old)));
    old.reset();
    assert!(uses_v2_0(&old));
}

#[test]
fn ai_denoise_on_a_v2_0_edit_keeps_its_blend_and_sliders() {
    let [mut old, mut new] = both();
    set_ai_denoise(&mut old, true);
    assert!(!old.ai_denoise.separate_chroma());
    assert_eq!(
        (old.ai_denoise.amount, old.luma_nr, old.color_nr),
        (50., 70., 60.)
    );
    old.ai_denoise.amount = 0.;
    set_ai_denoise(&mut old, false);
    set_ai_denoise(&mut old, true);
    assert!(old.ai_denoise.requested());
    set_ai_denoise(&mut new, true);
    assert!(new.ai_denoise.separate_chroma());
}

#[test]
fn cached_results_never_cross_versions() {
    let cpu = CpuRenderer::default();
    for (cfa, detail) in [
        ("RGGB", false),
        ("RGGB", true),
        (XTRANS, false),
        (XTRANS, true),
    ] {
        let raw = photo(cfa);
        let mut edits = both();
        for edit in &mut edits {
            edit.set_edge_demosaic(detail);
        }
        let crop = Some((40, 32, 96, 64));
        for (downsample, region) in [(1, None), (1, crop), (2, None), (4, None)] {
            let params = RenderParams { downsample, region };
            let cold = edits
                .clone()
                .map(|s| cpu.render(&raw, &s, &params).unwrap().image);
            let at = format!("{cfa} {detail} {params:?}");
            assert!(cold[0] != cold[1], "{at}: the versions look the same");
            let mut head = cpu
                .working_image_for_settings(&raw, &params, &edits[0], None)
                .unwrap();
            assert_eq!(head.matches_demosaic(&raw, &edits[1]), !detail, "{at}");
            for i in [0, 1, 0, 1, 1, 0] {
                if !head.matches_demosaic(&raw, &edits[i]) {
                    head = cpu
                        .working_image_for_settings(&raw, &params, &edits[i], None)
                        .unwrap();
                }
                let warm = cpu.render_working(&head, &raw, &edits[i], None).unwrap();
                if region.is_none() {
                    assert!(warm == cold[i], "{at}: version {i} used another's result");
                } else {
                    let own = cpu
                        .working_image_for_settings(&raw, &params, &edits[i], None)
                        .unwrap();
                    let own = cpu.render_working(&own, &raw, &edits[i], None).unwrap();
                    assert!(warm == own, "{at}: version {i} used another's result");
                }
            }
        }
    }
}

#[test]
fn v2_1_and_v2_2_can_share_a_photo_but_not_its_color() {
    let cpu = CpuRenderer::default();
    let raw = photo("RGGB");
    let edits = [V2Minor::V2_1, V2Minor::V2_2].map(|version| {
        let [_, mut edit] = both();
        edit.v2_minor = version;
        // Its result has the version in its key, so nothing would be shared.
        edit.set_edge_demosaic(false);
        edit
    });
    for downsample in [1, 2] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let cold = edits
            .clone()
            .map(|s| cpu.render(&raw, &s, &params).unwrap().image);
        assert!(cold[0] != cold[1], "{downsample}: the versions look alike");
        let head = cpu
            .working_image_for_settings(&raw, &params, &edits[0], None)
            .unwrap();
        for i in [0, 1, 0, 1, 1, 0] {
            assert!(head.matches_demosaic(&raw, &edits[i]));
            let warm = cpu.render_working(&head, &raw, &edits[i], None).unwrap();
            assert!(warm == cold[i], "{downsample}: version {i} is wrong");
        }
    }
}
