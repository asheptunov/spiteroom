use super::*;
use crate::smoke_helpers::app_in_develop;
use egui_kittest::{kittest::Queryable, Harness};
use rpe_core::test_support::saved_in_v2_0;

#[test]
fn smooth_vibrance_resets_independently_for_masks_and_photo() {
    let (mut app, _) = app_in_develop();
    let edit = app.develop.working_mut();
    saved_in_v2_0(edit);
    edit.smooth_vibrance = true;
    app.commit_edit();
    let ctx = Context::default();
    availability(&app, &ctx);
    assert!(ctx
        .data(|d| d.get_temp::<bool>(key().with(Side::Right)))
        .unwrap());
    app.enter_mask_mode();
    app.add_brush_mask();
    app.develop.working_mut().masks[0]
        .adjustments
        .smooth_vibrance = true;
    app.commit_edit();
    reset(&mut app, Some(Side::Detail), Some(0));
    assert!(app.develop.working().masks[0].adjustments.smooth_vibrance);
    reset(&mut app, Some(Side::Right), Some(0));
    assert!(!app.develop.working().masks[0].adjustments.smooth_vibrance);
    assert!(app.develop.working().smooth_vibrance);
    app.exit_mask_mode();
    reset(&mut app, Some(Side::Right), None);
    assert!(!app.develop.working().smooth_vibrance);
    app.undo();
    assert!(app.develop.working().smooth_vibrance);
}

#[test]
fn panel_reset_requires_confirmation_and_keeps_other_sections() {
    let (mut app, _) = app_in_develop();
    let w = app.develop.working_mut();
    w.upgrade_process();
    w.set_profile(rpe_core::Profile::Linear);
    assert!(w.set_working_space(rpe_core::color::WorkingSpace::LinearProPhoto));
    w.exposure = 1.;
    w.luma_nr = 12.;
    app.commit_edit();
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            header(ui, Side::Right);
            confirm(app, ui.ctx());
        },
        app,
    );
    h.run();
    for choice in ["Cancel", "Confirm reset"] {
        h.get_by_label("Reset").click();
        h.run();
        assert_eq!(h.state().develop.working().exposure, 1.);
        h.get_by_label(choice).click();
        h.run();
    }
    assert_eq!(h.state().develop.working().exposure, 0.);
    assert_eq!(h.state().develop.working().luma_nr, 12.);
    assert_eq!(h.state().develop.working().version, 1);
    assert_eq!(
        h.state().develop.working().profile,
        rpe_core::Profile::Camera
    );
    h.state_mut().undo();
    assert!(h.state().develop.working().uses_wide_linear());
}

#[test]
fn reset_keeps_the_previous_v2_color_steps_with_spread_protection() {
    let (mut app, _) = app_in_develop();
    let edit = app.develop.working_mut();
    assert!(edit.upgrade_process());
    edit.smooth_color_steps = false;
    edit.smooth_linear_highlights = false;
    edit.color_nr = 75.;
    app.commit_edit();
    reset(&mut app, None, None);
    let result = app.develop.working();
    assert_eq!(result.color_nr, 25.);
    assert!(result.limit_color_spread);
    assert!(!result.smooth_color_steps);
    assert!(!result.smooth_linear_highlights);
    assert!(result.smooth_camera_highlights);
}

#[test]
fn local_noise_blend_resets_only_with_mask_detail() {
    let (mut app, _) = app_in_develop();
    app.develop.working_mut().upgrade_process();
    app.enter_mask_mode();
    app.add_brush_mask();
    let a = &mut app.develop.working_mut().masks[0].adjustments;
    a.exposure = 0.5;
    a.blend_noise = true;
    app.commit_edit();
    reset(&mut app, Some(Side::Right), Some(0));
    let a = app.develop.working().masks[0].adjustments;
    assert!(a.blend_noise);
    assert_eq!(a.exposure, 0.);
    let ctx = Context::default();
    availability(&app, &ctx);
    assert_eq!(
        ctx.data(|d| d.get_temp::<bool>(key().with(Side::Detail))),
        Some(true)
    );
    reset(&mut app, Some(Side::Detail), Some(0));
    assert!(!app.develop.working().masks[0].adjustments.blend_noise);
    app.undo();
    assert!(app.develop.working().masks[0].adjustments.blend_noise);
}
