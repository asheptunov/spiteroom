use super::*;
use crate::smoke_helpers::app_in_develop;

#[test]
fn reset_availability_tracks_active_edits() {
    let (mut app, _) = app_in_develop();
    let ctx = Context::default();
    let enabled = |side: Side| ctx.data(|d| d.get_temp::<bool>(key().with(side))).unwrap();
    availability(&app, &ctx);
    assert!(!enabled(Side::Versions));
    app.develop.working_mut().contrast = 7.;
    availability(&app, &ctx);
    assert!(enabled(Side::Right) && enabled(Side::Versions) && !enabled(Side::Detail));
    reset(&mut app, Some(Side::Versions), None);
    availability(&app, &ctx);
    assert!(!enabled(Side::Versions));
}
#[test]
fn edge_demosaic_is_a_detail_setting() {
    let (mut app, _) = app_in_develop();
    let w = app.develop.working_mut();
    w.upgrade_process();
    w.edge_demosaic = true;
    app.commit_edit();
    let ctx = Context::default();
    availability(&app, &ctx);
    assert!(ctx
        .data(|d| d.get_temp::<bool>(key().with(Side::Detail)))
        .unwrap());
    reset(&mut app, Some(Side::Right), None);
    assert!(app.develop.working().uses_edge_demosaic());
    reset(&mut app, Some(Side::Detail), None);
    assert!(!app.develop.working().edge_demosaic);
    app.undo();
    assert!(app.develop.working().uses_edge_demosaic());
    reset(&mut app, None, None);
    assert!(!app.develop.working().edge_demosaic);
}

#[test]
fn float_sharpen_resets_with_detail_only_and_supports_undo() {
    let (mut app, _) = app_in_develop();
    let w = app.develop.working_mut();
    w.upgrade_process();
    w.float_sharpen = true;
    app.commit_edit();
    let ctx = Context::default();
    availability(&app, &ctx);
    assert!(ctx
        .data(|d| d.get_temp::<bool>(key().with(Side::Detail)))
        .unwrap());
    reset(&mut app, Some(Side::Right), None);
    assert!(app.develop.working().uses_float_sharpen());
    reset(&mut app, Some(Side::Detail), None);
    assert!(!app.develop.working().uses_float_sharpen());
    app.undo();
    assert!(app.develop.working().uses_float_sharpen());
    reset(&mut app, None, None);
    assert!(!app.develop.working().uses_float_sharpen());
}

#[test]
fn reset_detail_restores_luma_tuning_and_light_reset_preserves_it() {
    let (mut app, _) = app_in_develop();
    let w = app.develop.working_mut();
    w.upgrade_process();
    w.luma_detail = 78.;
    w.color_detail = 63.;
    w.color_smoothness = 35.;
    w.luma_contrast = 42.;
    reset(&mut app, Some(Side::Right), None);
    let w = app.develop.working();
    assert_eq!((w.luma_detail, w.luma_contrast), (78., 42.));
    assert_eq!((w.color_detail, w.color_smoothness), (63., 35.));
    reset(&mut app, Some(Side::Detail), None);
    let w = app.develop.working();
    assert_eq!((w.luma_detail, w.luma_contrast), (50., 0.));
    assert_eq!((w.color_detail, w.color_smoothness), (50., 50.));
}

#[test]
fn adaptive_tone_history_distinguishes_old_and_new_enables() {
    use rpe_core::AdaptiveToneVersion::{self as Rev, LocalContrastV13 as Current};
    for revision in [
        Rev::Global,
        Rev::LocalContrast,
        Rev::LocalContrastV2,
        Rev::LocalContrastV3,
        Rev::LocalContrastV4,
        Rev::LocalContrastV5,
        Rev::LocalContrastV6,
        Rev::LocalContrastV7,
        Rev::FixedRecovery,
    ] {
        let (mut app, _) = app_in_develop();
        let edit = app.develop.working_mut();
        edit.process_version = rpe_core::ProcessVersion::V2;
        edit.v2_minor = rpe_core::V2Minor::LATEST;
        edit.adaptive_tone = true;
        edit.adaptive_tone_version = revision;
        edit.shadows = 80.;
        let legacy = edit.clone();
        app.commit_edit();
        app.develop.working_mut().exposure = 0.5;
        app.commit_edit();
        app.undo();
        assert_eq!(app.develop.working(), &legacy);
        app.redo();
        assert_eq!(app.develop.working().adaptive_tone_version, revision);
        reset(&mut app, Some(Side::Right), None);
        assert_eq!(app.develop.working().adaptive_tone_version, Rev::Global);
        app.develop.working_mut().set_adaptive_tone(true);
        app.commit_edit();
        assert!(app.develop.working().uses_local_tone());
        reset(&mut app, Some(Side::Right), None);
        assert!(!app.develop.working().adaptive_tone);
        assert!(app.develop.working().to_json().is_ok());
        app.undo();
        assert_eq!(app.develop.working().adaptive_tone_version, Current);
        assert!(!app.develop.working().smooth_camera_highlights);
        assert!(!app.develop.working().smooth_linear_highlights);
        assert!(!app.develop.working().bounded_sharpen);
        assert!(!app.develop.working().smooth_low_bit_edges);
        assert!(!app.develop.working().sharpen_before_output);
        assert!(!app.develop.working().limit_color_spread);
        assert!(!app.develop.working().smooth_color_steps);
        assert!(!app.develop.working().normalize_short_neutral);
        assert!(!app.develop.working().profile_xy_white);
        app.redo();
        assert!(!app.develop.working().adaptive_tone);
    }
}

#[test]
fn panel_and_full_resets_preserve_rendering_process() {
    let (mut app, _) = app_in_develop();
    assert!(app.develop.working_mut().upgrade_process());
    app.commit_edit();
    for target in [Some(Side::Right), Some(Side::Versions), None] {
        app.develop.working_mut().contrast = 42.;
        app.develop
            .working_mut()
            .set_profile(rpe_core::Profile::Dcp(
                rpe_core::dcp::ProfileId::from_sha256([4; 32]),
            ));
        app.develop.working_mut().dcp_camera_tone = true;
        reset(&mut app, target, None);
        assert_eq!(app.develop.working().contrast, 0.);
        assert_eq!(app.develop.working().profile, rpe_core::Profile::Camera);
        assert!(!app.develop.working().dcp_camera_tone);
        assert!(app.develop.working().smooth_camera_highlights);
        assert!(app.develop.working().smooth_linear_highlights);
        assert!(app.develop.working().bounded_sharpen);
        assert!(app.develop.working().smooth_low_bit_edges);
        assert!(app.develop.working().sharpen_before_output);
        assert!(app.develop.working().limit_color_spread);
        assert!(app.develop.working().smooth_color_steps);
        assert!(app.develop.working().normalize_short_neutral);
        assert!(app.develop.working().profile_xy_white);
        assert_eq!(
            app.develop.working().process_version,
            rpe_core::ProcessVersion::V2
        );
    }
    let ctx = Context::default();
    availability(&app, &ctx);
    assert!(!ctx
        .data(|d| d.get_temp::<bool>(key().with(Side::Versions)))
        .unwrap());
}

#[test]
fn rate_reset_preserves_edits_and_can_be_undone_in_the_gallery() {
    let (mut app, _) = app_in_develop();
    let id = app.session.active_id().unwrap();
    app.set_rating(id, 4);
    app.set_flag(id, Flag::Pick);
    app.set_label(id, ColorLabel::Red);
    let previous = app.asset(id).unwrap().cull.clone();
    reset(&mut app, Some(Side::Bottom), None);
    let a = &app.asset(id).unwrap().cull;
    assert_eq!(
        (a.rating, a.flag, a.label),
        (0, Flag::Unflagged, ColorLabel::None)
    );
    app.session.enter_module(Module::Library);
    crate::v2_library::gallery_action(&mut app, Side::Undo);
    assert_eq!(app.asset(id).unwrap().cull, previous);
}
#[test]
fn reset_all_clears_masks_and_global_edits() {
    let (mut app, _) = app_in_develop();
    app.develop.working_mut().exposure = 1.;
    app.enter_mask_mode();
    app.add_brush_mask();
    assert!(!app.develop.working().masks.is_empty());
    reset(&mut app, None, None);
    assert_eq!(app.develop.working(), &DevelopSettings::default());
    assert!(app.mask_edit().is_none());
}
