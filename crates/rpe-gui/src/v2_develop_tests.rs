use super::*;
use crate::smoke_helpers::{app_in_develop, primary_clicks};
use egui_kittest::{kittest::Queryable, Harness};

type Editor = Harness<'static, RpeApp>;
fn workspace() -> Editor {
    editor_for(app_in_develop().0)
}

fn editor_for(app: RpeApp) -> Editor {
    editor_with_panel(app, Side::Right)
}

fn editor_with_panel(app: RpeApp, side: Side) -> Editor {
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            ui.columns(3, |cols| {
                if masking(app) {
                    app.mask_sections(&mut cols[0], true, false);
                }
                panel(app, Side::Top, &mut cols[1]);
                comparison_controls(app, &mut cols[1]);
                let right = &mut cols[2];
                match app.tool_mode() {
                    DevelopToolMode::Versions => app.versions_controls(right),
                    DevelopToolMode::Crop => panel(app, Side::Crop, right),
                    _ => panel(app, side, right),
                }
            });
            finish(app, ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(1080., 2200.));
    h.run();
    h
}

fn click(h: &mut Editor, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    primary_clicks(h, pos, 1);
}

fn raise(h: &mut Editor, label: &str) {
    slide(h, label, egui::Modifiers::default());
}

fn slide(h: &mut Editor, label: &str, modifiers: egui::Modifiers) {
    let rail = h
        .get_by_role_and_label(egui::accesskit::Role::Slider, label)
        .rect();
    let from = rail.center();
    let to = from + egui::vec2(rail.width() * 0.2, 0.);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers,
    };
    // The live preview can request continuous repaint while a pointer is down.
    for event in [
        egui::Event::PointerMoved(from),
        press(from, true),
        egui::Event::PointerMoved(from.lerp(to, 0.5)),
        egui::Event::PointerMoved(to),
        press(to, false),
    ] {
        h.input_mut().modifiers = modifiers;
        h.event(event);
        h.step();
    }
    h.input_mut().modifiers = egui::Modifiers::default();
    h.run();
}

#[test]
fn one_shadow_drag_is_one_undoable_edit() {
    let mut h = workspace();
    raise(&mut h, "Shadows");
    let value = h.state().develop.working().shadows;
    assert!(value > 0.);
    assert_eq!(h.state().develop.history.undo.len(), 1);
    h.state_mut().undo();
    h.run();
    assert_eq!(h.state().develop.working().shadows, 0.);
    h.state_mut().redo();
    h.run();
    assert_eq!(h.state().develop.working().shadows, value);
    h.state_mut().undo();
    h.run();
    raise(&mut h, "Highlights");
    assert!(h.state().develop.history.redo.is_empty());
}

#[test]
fn scopes_survive_editing_and_comparison() {
    let mut h = workspace();
    click(&mut h, "Waveform");
    click(&mut h, "RGB");
    raise(&mut h, "Exposure");
    assert!(h.state().develop.working().exposure > 0.);
    assert!(h.state().preview_state.hist_view() == HistogramView::Rgb);
    for (label, shell) in [
        ("Wipe", ComparisonShell::Wipe),
        ("Split", ComparisonShell::Split),
        ("Overlay", ComparisonShell::Single),
    ] {
        click(&mut h, label);
        assert_eq!(h.state().comparison().shell, shell);
    }
    assert!(h.state().comparison().toggled_before);
    click(&mut h, "Overlay");
    assert!(!h.state().comparison().toggled_before);
    for action in ["Overlay", "Wipe", "Split"] {
        click(&mut h, action);
        assert!(leave_comparison(h.state_mut()));
        assert!(!leave_comparison(h.state_mut()));
        h.run();
    }
    click(&mut h, "Luma");
    assert!(h.state().preview_state.hist_view() == HistogramView::Luma);
}

#[test]
fn layer_changes_do_not_affect_other_masks_or_global_exposure() {
    let mut h = workspace();
    h.state_mut().set_develop_tool_mode(DevelopToolMode::Mask);
    h.run();
    assert!(masking(h.state()));
    click(&mut h, "Linear");
    h.state_mut().add_geometry_mask(default_linear_geometry());
    h.run();
    raise(&mut h, "Exposure");
    let first = h.state().develop.working().masks[0].adjustments.exposure;
    assert!(first > 0.);
    click(&mut h, "Radial");
    h.state_mut().add_geometry_mask(default_radial_geometry());
    h.run();
    let working = h.state().develop.working();
    assert_eq!(working.exposure, 0.);
    assert_eq!(working.masks[1].adjustments.exposure, 0.);
    h.state_mut().delete_active_mask();
    h.run();
    let working = h.state().develop.working();
    assert_eq!(working.masks.len(), 1);
    assert_eq!(working.masks[0].adjustments.exposure, first);
}

#[test]
fn crop_tracks_each_settled_change_and_cancel() {
    let mut h = workspace();
    h.state_mut().set_develop_tool_mode(DevelopToolMode::Crop);
    h.run();
    for width in [0.8, 0.65] {
        h.state_mut().crop_edit_mut().unwrap().crop.width = width;
        h.run();
        assert_eq!(h.state().develop.working().crop.unwrap().width, width);
    }
    h.state_mut().undo();
    h.run();
    assert_eq!(h.state().crop_edit().unwrap().crop.width, 0.8);
    h.state_mut().redo();
    h.run();
    assert_eq!(h.state().crop_edit().unwrap().crop.width, 0.65);
    click(&mut h, "Cancel");
    assert_eq!(h.state().develop.working().crop, None);
    h.state_mut().undo();
    h.run();
    assert_eq!(h.state().develop.working().crop.unwrap().width, 0.65);
}

#[test]
fn edit_versions_use_independent_histories() {
    let mut h = workspace();
    let primary = h.state().develop.working_version;
    raise(&mut h, "Contrast");
    let old = h.state().develop.working().contrast;
    h.state_mut()
        .set_develop_tool_mode(DevelopToolMode::Versions);
    h.run();
    click(&mut h, "Create version");
    assert_ne!(h.state().develop.working_version, primary);
    assert!(h.state().develop.history.undo.is_empty());
    h.state_mut().set_develop_tool_mode(DevelopToolMode::Edit);
    h.run();
    resets::reset(h.state_mut(), Some(Side::Right), None);
    h.run();
    assert_eq!(h.state().develop.working().contrast, 0.);
    h.state_mut().select_version(primary.unwrap());
    assert_eq!(h.state().develop.working().contrast, old);
}

#[test]
fn custom_white_balance_returns_to_as_shot() {
    let mut h = workspace();
    // Independent sections remain available with Color adjustments closed.
    let color = h.get_by_label("Color adjustments").rect();
    let grade = h.get_by_label("Color grading").rect();
    let proof = h.get_by_label("Display and soft proof").rect();
    assert!(color.bottom() <= grade.top() && grade.bottom() <= proof.top());
    click(&mut h, "Color adjustments");
    let initial = h.state().develop.working().white_balance;
    assert_eq!(initial, WhiteBalance::AsShot);
    click(&mut h, "Custom");
    let WhiteBalance::Custom { temperature, tint } = h.state().develop.working().white_balance
    else {
        panic!("Custom white balance expected")
    };
    raise(&mut h, "Temp (K)");
    raise(&mut h, "Tint");
    let WhiteBalance::Custom {
        temperature: changed,
        tint: shift,
    } = h.state().develop.working().white_balance
    else {
        panic!("Slider lost custom white balance")
    };
    assert_ne!(temperature, changed);
    assert_ne!(tint, shift);
    click(&mut h, "As shot");
    assert_eq!(h.state().develop.working().white_balance, initial);
}

#[test]
fn fine_drag_and_double_click_reset() {
    let mut h = workspace();
    slide(&mut h, "Shadows", egui::Modifiers::SHIFT);
    let fine = h.state().develop.working().shadows;
    assert!(fine > 0.);
    let rail = h
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Shadows")
        .rect();
    primary_clicks(&mut h, rail.left_center() + egui::vec2(24., 0.), 2);
    assert_eq!(h.state().develop.working().shadows, 0.);
    raise(&mut h, "Shadows");
    assert!(fine < h.state().develop.working().shadows * 0.5);
}

#[test]
fn reset_preserves_edits_on_other_photo() {
    let (app, ids) = crate::smoke_helpers::app_with_photos(2);
    let mut h = editor_for(app);
    raise(&mut h, "Blacks");
    let first = h.state().develop.working().clone();
    assert_ne!(first.blacks, 0.);
    h.state_mut().session.set_active(ids[1]);
    h.state_mut().sync_working();
    h.run();
    raise(&mut h, "Highlights");
    assert_ne!(h.state().develop.working().highlights, 0.);
    resets::reset(h.state_mut(), Some(Side::Right), None);
    h.run();
    assert_eq!(h.state().develop.working(), &DevelopSettings::default());
    h.state_mut().session.set_active(ids[0]);
    h.state_mut().sync_working();
    assert_eq!(h.state().develop.working(), &first);
}

fn versions_editor() -> Editor {
    let mut h = workspace();
    h.set_size(egui::vec2(1100., 1800.));
    h.run();
    h
}

#[test]
fn named_snapshot_restores_full_edit() {
    let mut h = versions_editor();
    raise(&mut h, "Shadows");
    raise(&mut h, "Exposure");
    let saved = h.state().develop.working().clone();
    h.state_mut()
        .set_develop_tool_mode(DevelopToolMode::Versions);
    h.run();
    click(&mut h, "Snapshots");
    h.state_mut().snapshot_name_input = "Dusk".into();
    click(&mut h, "Create snapshot");
    h.state_mut().set_develop_tool_mode(DevelopToolMode::Edit);
    h.run();
    raise(&mut h, "Whites");
    assert_ne!(h.state().develop.working(), &saved);
    h.state_mut()
        .set_develop_tool_mode(DevelopToolMode::Versions);
    h.run();
    click(&mut h, "Snapshots");
    click(&mut h, "Restore  (Dusk)");
    assert_eq!(h.state().develop.working(), &saved);
}

#[test]
fn restore_selected_history_and_preserve_alternative() {
    let mut h = versions_editor();
    let photo = h.state().session.active_id();
    let primary = h.state().develop.working_version.unwrap();
    raise(&mut h, "Highlights");
    let previous = h.state().develop.working().clone();
    let entry = &h.state().develop.develop_history[0];
    let history_id = entry.id;
    let time = chrono::DateTime::parse_from_rfc3339(&entry.created_at)
        .unwrap()
        .with_timezone(&chrono::Local);
    let label = format!("{}  ·  {}", entry.label, time.format("%Y-%m-%d %H:%M:%S"));
    raise(&mut h, "Contrast");
    let current = h.state().develop.working().clone();
    h.state_mut()
        .set_develop_tool_mode(DevelopToolMode::Versions);
    h.run();
    click(&mut h, "Create version");
    let alternative = h.state().develop.working_version.unwrap();
    assert_ne!(alternative, primary);
    h.state_mut().select_version(primary);
    h.run();
    click(&mut h, "History");
    click(&mut h, &label);
    assert_eq!(h.state().develop.selected_history, Some(history_id));
    click(&mut h, &format!("Restore  ({label})"));
    assert_eq!(h.state().session.active_id(), photo);
    assert_eq!(h.state().develop.working(), &previous);
    let name = h
        .state()
        .develop
        .develop_versions
        .iter()
        .find(|v| v.id == alternative)
        .unwrap()
        .name
        .clone();
    click(&mut h, &name);
    assert_eq!(h.state().develop.working_version, Some(alternative));
    assert_eq!(h.state().develop.working(), &current);
    click(&mut h, &format!("Delete  ({name})"));
    assert_eq!(h.state().develop.working_version, Some(primary));
    assert_eq!(h.state().develop.working(), &previous);
    assert_eq!(h.state().develop.develop_versions.len(), 1);
}

#[test]
fn crop_lens_preview_keeps_the_mask_until_confirmed() {
    let mut app = app_in_develop().0;
    app.set_develop_tool_mode(DevelopToolMode::Mask);
    let mut h = editor_with_panel(app, Side::Crop);
    assert!(masking(h.state()));
    assert!(h.state().crop_edit().is_none());
    h.state_mut().set_develop_tool_mode(DevelopToolMode::Crop);
    h.run();
    assert!(!masking(h.state()));
    assert!(h.state().crop_edit().is_some());
}

#[test]
fn detail_lens_edits_only_the_active_mask() {
    let mut app = app_in_develop().0;
    app.set_develop_tool_mode(DevelopToolMode::Mask);
    let mut h = editor_with_panel(app, Side::Detail);
    click(&mut h, "Linear");
    h.state_mut().add_geometry_mask(default_linear_geometry());
    h.run();
    assert!(h.query_by_label("Exposure").is_none());
    raise(&mut h, "Local Sharpness");
    let working = h.state().develop.working();
    assert!(working.masks[0].adjustments.sharpness > 0.);
    assert_eq!(working.exposure, 0.);
}

#[test]
fn recent_actions_reports_slider_name_and_final_value() {
    let mut h = workspace();
    v2::enable(&h.ctx, true);
    v2::lenses::restore(
        &h.ctx,
        v2::lenses::Options {
            action_feedback: true,
            ..Default::default()
        },
    );
    h.run();
    raise(&mut h, "Shadows");
    let ctx = h.ctx.clone();
    let _ = ctx.run_ui(Default::default(), |ui| {
        crate::cull_toast::finish_frame(h.state_mut(), ui.ctx())
    });
    let text = &h
        .state()
        .cull_toast
        .visible_at(std::time::Instant::now())
        .unwrap()
        .text;
    let value: f32 = text
        .strip_prefix("Set Shadows to ")
        .unwrap()
        .parse()
        .unwrap();
    assert!((value - h.state().develop.working().shadows).abs() < 0.01);
}

#[test]
fn masked_color_grading_drag_suppresses_and_restores_tint() {
    let (mut app, _) = app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Mask);
    app.add_geometry_mask(default_linear_geometry());
    let key = egui::Id::new("test tint opacity");
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            app.masking_local_adjustments(ui, 0, false, "Color grading");
            let opacity = guide_opacity(app, ui, egui::Rect::NOTHING);
            ui.ctx().data_mut(|d| d.insert_temp(key, opacity));
        },
        app,
    );
    h.set_size(egui::vec2(420., 680.));
    crate::v2::enable(&h.ctx, true);
    h.run();

    let wheel = h.get_by_label("Color wheel").rect();
    let from = wheel.center();
    let to = from + egui::vec2(wheel.width() * 0.25, 0.);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let opacity = |h: &Editor| h.ctx.data(|d| d.get_temp::<f32>(key).unwrap());
    for event in [
        egui::Event::PointerMoved(from),
        button(from, true),
        egui::Event::PointerMoved(to),
    ] {
        h.event(event);
        h.step();
    }
    assert_eq!(opacity(&h), 0.);
    h.event(button(to, false));
    h.step();
    assert_eq!(opacity(&h), 1.);
}
