//! Shared driver for the #527 tests: the whole app frame, either interface,
//! with real key and pointer events.
use super::*;
use egui::{vec2, Event, Key, Modifiers};
use egui_kittest::{kittest::Queryable, Harness};

pub(crate) type App = Harness<'static, RpeApp>;
pub(crate) const UIS: [bool; 2] = [false, true];

pub(crate) fn name(preview: bool) -> &'static str {
    if preview {
        "New UI"
    } else {
        "Classic UI"
    }
}

/// Point every saved preference at a throwaway folder. `RpeApp::new` reads and
/// writes the real ones, so a test would change the developer's own settings and
/// depend on whatever they hold.
fn isolate(app: &mut RpeApp) {
    let dir = tempfile::tempdir().unwrap().keep();
    app.settings_flow.settings = crate::settings::Settings::default();
    app.settings_flow.settings.auto_check_updates = false;
    app.settings_flow.settings_path = Some(dir.join("settings.json"));
    app.catalog_flow.preferences = Default::default();
    app.catalog_flow.preferences_path = None;
}

pub(crate) fn launch(app: RpeApp, preview: bool) -> App {
    launch_at(app, preview, 0.25)
}

/// With this many seconds from one frame to the next. The usual quarter of a
/// second skips over every fade.
pub(crate) fn launch_at(mut app: RpeApp, preview: bool, step: f32) -> App {
    isolate(&mut app);
    let mut frame = eframe::Frame::_new_kittest();
    let mut h = Harness::builder()
        .with_step_dt(step)
        .build_ui_state(move |ui, app: &mut RpeApp| app.ui(ui, &mut frame), app);
    crate::configure_egui(&h.ctx);
    crate::v2::enable(&h.ctx, preview);
    h.set_size(vec2(1600., 1400.));
    settle(&mut h);
    h
}

/// Previews of the synthetic photos keep asking for repaints, so a bounded
/// number of frames replaces `run`.
pub(crate) fn settle(h: &mut App) {
    h.run_steps(8);
}

pub(crate) fn press_with(h: &mut App, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.input_mut().modifiers = modifiers;
        h.event(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
        h.step();
    }
    h.input_mut().modifiers = Modifiers::NONE;
    settle(h);
}

pub(crate) fn press(h: &mut App, key: Key) {
    press_with(h, key, Modifiers::NONE);
}

pub(crate) fn undo(h: &mut App) {
    press_with(h, Key::Z, Modifiers::COMMAND);
}

pub(crate) fn redo(h: &mut App) {
    press_with(h, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
}

pub(crate) fn click(h: &mut App, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    click_at(h, pos);
}

pub(crate) fn click_at(h: &mut App, pos: egui::Pos2) {
    drag(h, &[pos]);
}

/// Press at the first point, move through the rest, release at the last.
pub(crate) fn drag(h: &mut App, path: &[egui::Pos2]) {
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(path[0]));
    h.step();
    h.event(button(path[0], true));
    h.step();
    for &pos in &path[1..] {
        h.event(Event::PointerMoved(pos));
        h.step();
    }
    h.event(button(path[path.len() - 1], false));
    h.step();
    settle(h);
}

/// Move keyboard focus to the node with `role` and `label`, as Tab or a
/// screen reader would.
pub(crate) fn focus(h: &mut App, role: egui::accesskit::Role, label: &str) {
    h.get_by_role_and_label(role, label).focus();
    settle(h);
}

/// Open the adjustment sliders. Classic UI always shows them; New UI
/// pins them behind the Adjust lens.
pub(crate) fn open_adjust(h: &mut App, preview: bool) {
    if preview {
        click(h, "Adjust");
    }
}

pub(crate) fn slider_rect(h: &App, label: &str) -> egui::Rect {
    h.get_by_role_and_label(egui::accesskit::Role::Slider, label)
        .rect()
}

/// One settled pointer drag along a named slider.
pub(crate) fn drag_named_slider(h: &mut App, label: &str) {
    let rail = slider_rect(h, label);
    let from = rail.center();
    let to = from + vec2(rail.width() * 0.2, 0.);
    drag(h, &[from, from.lerp(to, 0.5), to]);
}
