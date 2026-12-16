use super::*;
use crate::smoke_helpers::{app_in_develop, primary_clicks};
use egui_kittest::{kittest::Queryable, Harness};

type Editor = Harness<'static, RpeApp>;
fn workspace() -> Editor {
    let (app, _) = app_in_develop();
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            ui.columns(3, |cols| {
                masks(app, &mut cols[0]);
                panel(app, Side::Top, &mut cols[1]);
                panel(app, Side::Right, &mut cols[2]);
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
    let rail = h
        .get_by_role_and_label(egui::accesskit::Role::Slider, label)
        .rect();
    let from = rail.center();
    let to = from + egui::vec2(rail.width() * 0.2, 0.);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Default::default(),
    };
    // The live preview can request continuous repaint while a pointer is down.
    for event in [
        egui::Event::PointerMoved(from),
        press(from, true),
        egui::Event::PointerMoved(from.lerp(to, 0.5)),
        egui::Event::PointerMoved(to),
        press(to, false),
    ] {
        h.event(event);
        h.step();
    }
    h.run();
}

#[test]
fn one_shadow_drag_is_one_undoable_edit() {
    let mut h = workspace();
    raise(&mut h, "Shadows");
    let value = h.state().develop.working().shadows;
    assert!(value > 0.);
    assert_eq!(h.state().develop.history.undo.len(), 1);
    click(&mut h, "Undo");
    assert_eq!(h.state().develop.working().shadows, 0.);
    click(&mut h, "Redo");
    assert_eq!(h.state().develop.working().shadows, value);
    click(&mut h, "Undo");
    raise(&mut h, "Highlights");
    assert!(h.state().develop.history.redo.is_empty());
}

#[test]
fn scopes_survive_editing_and_comparison() {
    let mut h = workspace();
    click(&mut h, "RGB");
    raise(&mut h, "Exposure");
    assert!(h.state().develop.working().exposure > 0.);
    assert!(h.state().preview_state.hist_view() == HistogramView::Rgb);
    for (label, shell) in [
        ("Wipe", ComparisonShell::Wipe),
        ("Split", ComparisonShell::Split),
        ("Single", ComparisonShell::Single),
    ] {
        click(&mut h, label);
        assert_eq!(h.state().comparison().shell, shell);
    }
    click(&mut h, "Show before");
    assert!(h.state().comparison().toggled_before);
    click(&mut h, "Show after");
    assert!(!h.state().comparison().toggled_before);
    click(&mut h, "Luma");
    assert!(h.state().preview_state.hist_view() == HistogramView::Luma);
}

#[test]
fn layer_changes_do_not_affect_other_masks_or_global_exposure() {
    let mut h = workspace();
    click(&mut h, "Mask");
    assert!(masking(h.state()));
    click(&mut h, "Linear");
    raise(&mut h, "Exposure");
    let first = h.state().develop.working().masks[0].adjustments.exposure;
    assert!(first > 0.);
    click(&mut h, "Radial");
    let working = h.state().develop.working();
    assert_eq!(working.exposure, 0.);
    assert_eq!(working.masks[1].adjustments.exposure, 0.);
    click(&mut h, "Show mask before");
    assert!(h.state().mask_before_preview_active());
    click(&mut h, "Show mask after");
    click(&mut h, "Delete mask");
    let working = h.state().develop.working();
    assert_eq!(working.masks.len(), 1);
    assert_eq!(working.masks[0].adjustments.exposure, first);
}

#[test]
fn crop_tracks_each_settled_change_and_cancel() {
    let mut h = workspace();
    click(&mut h, "Crop");
    for width in [0.8, 0.65] {
        h.state_mut().crop_edit_mut().unwrap().crop.width = width;
        h.run();
        assert_eq!(h.state().develop.working().crop.unwrap().width, width);
    }
    click(&mut h, "Undo");
    assert_eq!(h.state().crop_edit().unwrap().crop.width, 0.8);
    click(&mut h, "Redo");
    assert_eq!(h.state().crop_edit().unwrap().crop.width, 0.65);
    click(&mut h, "Cancel");
    assert_eq!(h.state().develop.working().crop, None);
    click(&mut h, "Undo");
    assert_eq!(h.state().develop.working().crop.unwrap().width, 0.65);
}

#[test]
fn edit_versions_use_independent_histories() {
    let mut h = workspace();
    let primary = h.state().develop.working_version;
    raise(&mut h, "Contrast");
    let old = h.state().develop.working().contrast;
    click(&mut h, "Versions");
    click(&mut h, "Create version");
    assert_ne!(h.state().develop.working_version, primary);
    assert!(h.state().develop.history.undo.is_empty());
    click(&mut h, "Adjust");
    click(&mut h, "Reset adjustments");
    assert_eq!(h.state().develop.working().contrast, 0.);
    h.state_mut().select_version(primary.unwrap());
    assert_eq!(h.state().develop.working().contrast, old);
}
