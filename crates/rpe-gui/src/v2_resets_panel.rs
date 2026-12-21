use super::*;
use crate::smoke_helpers::app_in_develop;
use egui_kittest::{kittest::Queryable, Harness};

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
