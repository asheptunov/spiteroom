//! Process compatibility at the public serialization and rendering boundaries.

use rpe_core::{
    xmp::XmpSidecar, CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, RenderParams,
    Renderer,
};

const LEGACY: &str = r#"{
    "version":1,"white_balance":{"mode":"as_shot"},"exposure":0.7,
    "contrast":10,"highlights":-65,"shadows":55,"whites":5,"blacks":-10,
    "vibrance":7,"saturation":2,"color_nr":40,"luma_nr":25
}"#;

#[test]
fn process_version_round_trips_legacy_edits_and_pixels() {
    let legacy = DevelopSettings::from_json(LEGACY).unwrap();
    assert_eq!(legacy.process_version, ProcessVersion::V1);
    assert_eq!(
        DevelopSettings::default().process_version,
        ProcessVersion::V1
    );
    let saved = legacy.to_json().unwrap();
    let fields: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(fields["version"], 1);
    assert_eq!(fields["process_version"], "v1");
    let reopened = DevelopSettings::from_json(&saved).unwrap();
    assert_eq!(reopened, legacy);

    let raw = DecodedRaw {
        metadata: serde_json::from_str(
            r#"{
            "make":"test","model":"ramp","orientation":"Normal","width":32,"height":16,
            "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
            "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
        }"#,
        )
        .unwrap(),
        width: 32,
        height: 16,
        samples: (0..512).map(|i| i * 8).collect(),
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    };
    let renderer = CpuRenderer::default();
    for params in [
        RenderParams::full(),
        RenderParams {
            downsample: 2,
            ..Default::default()
        },
    ] {
        let expected = renderer.render(&raw, &legacy, &params).unwrap().image;
        let head = renderer.working_image(&raw, &params, None).unwrap();
        let cached = renderer
            .render_working(&head, &raw, &reopened, None)
            .unwrap();
        assert_eq!(cached, expected);
        assert_eq!(
            renderer.render(&raw, &reopened, &params).unwrap().image,
            expected
        );
    }
}

#[test]
fn upgrade_selects_current_process_revisions_and_reset_keeps_them() {
    let legacy = DevelopSettings::from_json(LEGACY).unwrap();
    let mut upgraded = legacy.clone();
    assert!(upgraded.upgrade_process());
    assert!(!upgraded.upgrade_process());
    assert_eq!(
        upgraded,
        DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: rpe_core::V2Minor::LATEST,
            adaptive_tone: true,
            adaptive_tone_version: rpe_core::AdaptiveToneVersion::FixedRecoveryV13,
            edge_demosaic: true,
            spatial_dehaze: true,
            scene_haze: true,
            scene_dehaze: true,
            smooth_vibrance: true,
            float_sharpen: true,
            protect_color_fringes: true,
            preserve_point_colors: true,
            noise_before_local: true,
            signed_color_guide: true,
            balance_xtrans_guide: true,
            align_xtrans_color: true,
            smooth_mottling: true,
            smooth_bayer_shadows: true,
            signed_luminance: true,
            match_xtrans_preview: true,
            smooth_camera_highlights: true,
            smooth_linear_highlights: true,
            linear_color_adjust: true,
            dng_lens_correction: true,
            bounded_sharpen: true,
            smooth_low_bit_edges: true,
            sharpen_before_output: true,
            limit_color_spread: true,
            smooth_color_steps: true,
            smooth_edge_support: true,
            limit_edge_tint: true,
            smooth_halo_guard: true,
            normalize_short_neutral: true,
            profile_xy_white: true,
            ..legacy
        }
    );
    assert_eq!(
        DevelopSettings::from_json(&upgraded.to_json().unwrap()).unwrap(),
        upgraded
    );
    upgraded.reset();
    assert_eq!(
        upgraded,
        DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: rpe_core::V2Minor::LATEST,
            adaptive_tone: true,
            adaptive_tone_version: rpe_core::AdaptiveToneVersion::FixedRecoveryV13,
            edge_demosaic: true,
            spatial_dehaze: true,
            scene_haze: true,
            scene_dehaze: true,
            smooth_vibrance: true,
            float_sharpen: true,
            protect_color_fringes: true,
            preserve_point_colors: true,
            noise_before_local: true,
            signed_color_guide: true,
            balance_xtrans_guide: true,
            align_xtrans_color: true,
            smooth_mottling: true,
            smooth_bayer_shadows: true,
            signed_luminance: true,
            match_xtrans_preview: true,
            smooth_camera_highlights: true,
            smooth_linear_highlights: true,
            linear_color_adjust: true,
            dng_lens_correction: true,
            bounded_sharpen: true,
            smooth_low_bit_edges: true,
            sharpen_before_output: true,
            limit_color_spread: true,
            smooth_color_steps: true,
            smooth_edge_support: true,
            limit_edge_tint: true,
            smooth_halo_guard: true,
            normalize_short_neutral: true,
            profile_xy_white: true,
            ..Default::default()
        }
    );
}

#[test]
fn only_a_local_noise_edit_updates_old_v2_mask_compositing() {
    let mut s = DevelopSettings::from_json(LEGACY).unwrap();
    rpe_core::develop::use_current_noise_filters(&mut s);
    assert!(!s.noise_before_local);
    s.process_version = ProcessVersion::V2;
    s.v2_minor = rpe_core::V2Minor::LATEST;
    s.mark_color_nr_edit();
    s.mark_luma_nr_edit();
    s.signed_luminance = false;
    assert!(!s.to_json().unwrap().contains("noise_before_local"));
    assert!(!s.to_json().unwrap().contains("limit_color_spread"));
    assert!(!s.to_json().unwrap().contains("smooth_color_steps"));
    assert!(!s.to_json().unwrap().contains("limit_edge_tint"));
    let mut restored = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
    assert!(!restored.noise_before_local);
    assert!(!restored.signed_luminance);
    rpe_core::develop::use_current_noise_filters(&mut restored);
    assert!(restored.noise_before_local);
    assert!(restored.signed_luminance);
    assert!(!restored.upgrade_process());
    assert!(!restored.limit_color_spread);
    assert!(!restored.smooth_color_steps);
    assert_eq!(
        DevelopSettings::from_json(&restored.to_json().unwrap()).unwrap(),
        restored
    );
    restored.reset();
    assert!(!restored.limit_color_spread);
    assert!(!restored.smooth_color_steps);
}

#[test]
fn only_a_fresh_upgrade_balances_the_xtrans_guide() {
    let mut current = DevelopSettings::default();
    assert!(!current.to_json().unwrap().contains("balance_xtrans_guide"));
    assert!(current.upgrade_process());
    current.reset();
    assert!(current.balance_xtrans_guide);
    let mut previous = current.clone();
    previous.balance_xtrans_guide = false;
    let json = previous.to_json().unwrap();
    assert!(!json.contains("balance_xtrans_guide"));
    let mut replay = DevelopSettings::from_json(&json).unwrap();
    assert!(!replay.upgrade_process());
    replay.set_edge_demosaic(true);
    replay.mark_color_nr_edit();
    replay.reset();
    assert!(!replay.balance_xtrans_guide);
    assert_eq!(
        DevelopSettings::from_json(&current.to_json().unwrap()).unwrap(),
        current
    );
}

#[test]
fn only_a_fresh_v2_upgrade_enables_smooth_color_edge_support() {
    let mut s = DevelopSettings::default();
    assert!(!s.to_json().unwrap().contains("smooth_edge_support"));
    assert!(s.upgrade_process());
    assert!(s.smooth_edge_support);
    s.reset();
    assert!(s.smooth_edge_support);

    // Existing V2 with all preceding Color revisions active, including
    // the correction for strong Color. No slider or mask changes its default.
    s.smooth_edge_support = false;
    let saved = s.to_json().unwrap();
    assert!(!saved.contains("smooth_edge_support"));
    let mut old = DevelopSettings::from_json(&saved).unwrap();
    assert!(!old.upgrade_process());
    old.mark_color_nr_edit();
    rpe_core::develop::use_current_noise_filters(&mut old);
    assert!(!old.smooth_edge_support && old.limit_edge_tint);
    old.reset();
    assert_eq!(old, s);
}

#[test]
fn only_luminance_edits_select_the_new_shadow_filter_on_old_v2() {
    let mut legacy = DevelopSettings::from_json(LEGACY).unwrap();
    assert!(legacy.set_slider("luma_nr", 90.));
    assert!(!legacy.smooth_mottling);
    assert!(!legacy.smooth_bayer_shadows);
    assert!(!legacy.signed_luminance);
    assert!(!legacy.match_xtrans_preview);
    legacy.process_version = ProcessVersion::V2;
    legacy.v2_minor = rpe_core::V2Minor::LATEST;
    assert!(legacy.set_slider("color_detail", 75.));
    assert!(!legacy.to_json().unwrap().contains("smooth_mottling"));
    legacy.smooth_mottling = true;
    let legacy = DevelopSettings::from_json(&legacy.to_json().unwrap()).unwrap();
    assert!(!legacy.to_json().unwrap().contains("smooth_bayer_shadows"));
    assert!(!legacy.to_json().unwrap().contains("signed_luminance"));
    assert!(!legacy.to_json().unwrap().contains("match_xtrans_preview"));
    for slider in ["color_nr", "color_detail", "color_smoothness"] {
        let mut edit = legacy.clone();
        assert!(edit.set_slider(slider, 35.));
        assert!(!edit.signed_luminance);
    }
    for slider in ["luma_nr", "luma_detail", "luma_contrast"] {
        let mut edit = legacy.clone();
        assert!(edit.set_slider(slider, 85.));
        assert!(edit.smooth_mottling);
        assert!(edit.smooth_bayer_shadows);
        assert!(edit.signed_luminance);
        assert!(edit.match_xtrans_preview);
        assert_eq!(
            DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap(),
            edit
        );
    }
}

#[test]
fn previous_continuous_color_waits_for_a_color_or_local_noise_edit() {
    let mut s = DevelopSettings::default();
    assert!(s.upgrade_process());
    s.limit_edge_tint = false;
    s.color_nr = 60.;
    let json = s.to_json().unwrap();
    assert!(!json.contains("limit_edge_tint"));
    let mut old = DevelopSettings::from_json(&json).unwrap();
    assert!(!old.upgrade_process());
    assert!(old.set_slider("exposure", 0.5));
    assert!(old.set_slider("luma_nr", 35.));
    old.set_edge_demosaic(true);
    assert!(!old.limit_edge_tint);
    for name in ["color_nr", "color_detail", "color_smoothness"] {
        let mut changed = old.clone();
        assert!(changed.set_slider(name, 75.));
        assert!(changed.limit_edge_tint);
        assert_eq!(
            DevelopSettings::from_json(&changed.to_json().unwrap()).unwrap(),
            changed
        );
    }
    old.reset();
    assert!(!old.limit_edge_tint);
    rpe_core::develop::use_current_noise_filters(&mut old);
    assert!(old.limit_edge_tint);
    assert!(old.smooth_halo_guard);

    // Earlier V2 edits with smooth_edge_support wait for a Color or Local Noise edit.
    let mut prior = DevelopSettings::default();
    assert!(prior.upgrade_process());
    prior.smooth_halo_guard = false;
    let saved = prior.to_json().unwrap();
    assert!(!saved.contains("smooth_halo_guard"));
    let mut restored = DevelopSettings::from_json(&saved).unwrap();
    assert!(restored.set_slider("exposure", 0.25));
    assert!(!restored.smooth_halo_guard);
    assert!(restored.set_slider("color_nr", 60.));
    assert!(restored.smooth_halo_guard);
}

#[test]
fn older_v2_color_filter_survives_until_a_manual_color_edit() {
    let json = LEGACY.replace("\"version\":1", "\"version\":1,\"process_version\":\"v2\"");
    let mut edit = DevelopSettings::from_json(&json).unwrap();
    assert!(!edit.upgrade_process());
    assert!(edit.set_slider("exposure", 0.5));
    assert!(edit.set_slider("luma_nr", 65.));
    assert!(!edit.protect_color_fringes);
    assert!(!edit.preserve_point_colors);
    assert!(!edit.to_json().unwrap().contains("protect_color_fringes"));
    assert!(!edit.to_json().unwrap().contains("preserve_point_colors"));
    assert!(!edit.to_json().unwrap().contains("signed_color_guide"));
    assert!(!edit.to_json().unwrap().contains("align_xtrans_color"));
    for slider in ["color_nr", "color_detail", "color_smoothness"] {
        let mut changed = edit.clone();
        assert!(changed.set_slider(slider, 75.));
        assert!(changed.protect_color_fringes);
        assert!(changed.preserve_point_colors);
        assert!(changed.signed_color_guide);
        assert!(changed.align_xtrans_color);
        assert_eq!(
            DevelopSettings::from_json(&changed.to_json().unwrap()).unwrap(),
            changed
        );
    }
    let mut legacy = DevelopSettings::from_json(LEGACY).unwrap();
    assert!(legacy.set_slider("color_nr", 75.));
    assert!(!legacy.protect_color_fringes);
    assert!(!legacy.preserve_point_colors);
    assert!(!legacy.signed_color_guide);
    assert!(!legacy.align_xtrans_color);
    edit.signed_luminance = false;
    edit.match_xtrans_preview = false;
    edit.set_edge_demosaic(false);
    assert!(!edit.signed_color_guide);
    assert!(!edit.align_xtrans_color);
    assert!(!edit.match_xtrans_preview);
    edit.set_edge_demosaic(true);
    assert!(edit.signed_color_guide);
    assert!(edit.align_xtrans_color);
    assert!(edit.match_xtrans_preview);
    assert!(!edit.signed_luminance);
}

#[test]
fn working_space_is_opt_in_and_only_wide_recipes_need_schema_two() {
    use rpe_core::{color::WorkingSpace::*, develop::DEVELOP_SCHEMA_VERSION, Profile};
    let mut edit = DevelopSettings::from_json(LEGACY).unwrap();
    edit.set_profile(Profile::Linear);
    assert_eq!(edit.working_space, LinearSrgb);
    assert!(!edit.set_working_space(LinearProPhoto));
    assert_eq!(edit.version, 1);
    assert!(!edit.to_json().unwrap().contains("working_space"));
    edit.upgrade_process();
    let ordinary = edit.to_json().unwrap();
    assert_eq!(edit.version, 1);
    assert!(!ordinary.contains("working_space"));
    assert!(edit.set_working_space(LinearProPhoto));
    edit.set_profile(Profile::Linear);
    assert!(edit.uses_wide_linear());
    assert_eq!(edit.version, DEVELOP_SCHEMA_VERSION);
    assert_eq!(edit.version, 2);
    let wide = edit.to_json().unwrap();
    assert!(wide.contains(r#""working_space":"linear_prophoto""#));
    assert_eq!(DevelopSettings::from_json(&wide).unwrap(), edit);
    let mut reset = edit.clone();
    reset.reset();
    assert_eq!(reset.working_space, LinearSrgb);
    assert_eq!(reset.version, 1);
    for other in [
        Profile::Camera,
        Profile::Monochrome,
        Profile::Dcp(rpe_core::dcp::ProfileId::from_sha256([1; 32])),
    ] {
        let mut changed = edit.clone();
        changed.set_profile(other);
        assert!(!changed.set_working_space(LinearProPhoto));
        assert!(!changed.uses_wide_linear());
        changed.set_profile(Profile::Linear);
        assert_eq!(changed.to_json().unwrap(), ordinary);
    }
    assert!(edit.set_working_space(LinearSrgb));
    assert_eq!(edit.to_json().unwrap(), ordinary);
}

#[test]
fn working_space_rejects_mismatched_or_unknown_recipes() {
    use rpe_core::{color::WorkingSpace, Profile};
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.set_profile(Profile::Linear);
    edit.set_working_space(WorkingSpace::LinearProPhoto);
    let json = edit.to_json().unwrap();
    for invalid in [
        json.replace("linear_prophoto", "unknown_space"),
        json.replace(r#""profile":"linear""#, r#""profile":"camera""#),
        json.replace(r#""version":2"#, r#""version":1"#),
        json.replace(r#""v2""#, r#""v1""#),
    ] {
        assert!(DevelopSettings::from_json(&invalid).is_err());
    }
    edit.process_version = ProcessVersion::V1;
    assert!(!edit.uses_wide_linear());
    assert!(edit.to_json().is_err());
    edit.process_version = ProcessVersion::V2;
    edit.v2_minor = rpe_core::V2Minor::LATEST;
    edit.profile = Profile::Camera;
    assert!(!edit.uses_wide_linear());
    assert!(edit.to_json().is_err());
}

#[test]
fn process_version_rejects_unknown_values_instead_of_using_defaults() {
    let mut fields: serde_json::Value = serde_json::from_str(LEGACY).unwrap();
    for invalid in [
        serde_json::json!("v999"),
        serde_json::json!(0),
        serde_json::Value::Null,
    ] {
        fields["process_version"] = invalid;
        assert!(DevelopSettings::from_json(&fields.to_string()).is_err());
    }
}

#[test]
fn process_version_is_independent_of_adobe_xmp() {
    let sidecar = XmpSidecar::from_xmp(
        r#"
        <rdf:Description xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
                         xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                         crs:ProcessVersion="15.4" crs:Exposure2012="1.0"/>
    "#,
    )
    .unwrap();
    assert_eq!(sidecar.develop.exposure, 1.0);
    assert_eq!(sidecar.develop.process_version, ProcessVersion::default());
    assert!(!sidecar.to_xmp().contains("ProcessVersion"));
}

#[test]
fn a_new_v2_edit_starts_with_every_improvement_and_a_reset_keeps_them() {
    use rpe_core::{
        develop::{offers_v2_switch, reset_defaults, uses_fixed_recovery},
        test_support::saved_in_v2_0,
    };
    let on = |edit: &DevelopSettings| {
        [
            edit.uses_adaptive_tone(),
            uses_fixed_recovery(edit),
            edit.uses_spatial_dehaze(),
            edit.smooth_vibrance,
            edit.uses_edge_demosaic(),
            edit.uses_float_sharpen(),
        ]
    };
    let mut new = DevelopSettings::default();
    new.upgrade_process();
    let mut old = DevelopSettings::default();
    saved_in_v2_0(&mut old);
    for (mut edit, expected) in [(new, true), (old, false), (Default::default(), false)] {
        let v2 = edit.process_version == ProcessVersion::V2;
        assert_eq!(on(&edit), [expected; 6]);
        assert_eq!(offers_v2_switch(&edit, expected), v2 && !expected);
        assert_eq!(on(&reset_defaults(&edit)), [expected; 6]);
        edit.exposure = 1.;
        edit.reset();
        assert_eq!(edit, reset_defaults(&edit));
        assert_eq!(on(&edit), [expected; 6]);
    }
}

#[test]
fn choosing_v2_is_not_an_edit() {
    let mut new = DevelopSettings::default();
    new.upgrade_process();
    let mut first = DevelopSettings::default();
    rpe_core::test_support::saved_in_v2_0(&mut first);
    for mut edit in [new, first] {
        assert!(edit.is_identity());
        let improvements = edit.smooth_vibrance;
        edit.smooth_vibrance = !improvements;
        assert!(!edit.is_identity());
        edit.smooth_vibrance = improvements;
        edit.exposure = 0.1;
        assert!(!edit.is_identity());
        edit.reset();
        assert!(edit.is_identity());
    }
}
