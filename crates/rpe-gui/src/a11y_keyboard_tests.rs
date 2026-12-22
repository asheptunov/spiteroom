//! #527: the core workflow and the keybinding editor with no pointer at all.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use egui::{accesskit::Role, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};

/// Press Tab until a button or slider with this label has focus.
fn tab_to(h: &mut App, label: &str) {
    let mut seen = Vec::new();
    for _ in 0..300 {
        press(h, Key::Tab);
        let found = h.query_all_by_label_contains(label).any(|n| {
            let node = n.accesskit_node();
            node.is_focused()
        });
        if found {
            return;
        }
        let focused = h.query_all_by(|n| n.is_focused()).next().map(|n| {
            let node = n.accesskit_node();
            format!(
                "{:?} {:?} {:?}",
                node.role(),
                node.label(),
                node.labelled_by().next().and_then(|l| l.label())
            )
        });
        if !seen.contains(&focused) {
            seen.push(focused);
        }
    }
    let app = h.state();
    panic!(
        "{:?}: Tab never reached {label:?}; focused {seen:#?}",
        app.session.module()
    );
}

#[test]
fn open_select_edit_undo_export_and_return_without_a_pointer() {
    for preview in UIS {
        let (mut app, ids) = app_with_photos(3);
        app.session.enter_module(Module::Library);
        let mut h = launch(app, preview);
        let why = name(preview);

        if preview {
            press(&mut h, Key::ArrowRight);
            assert_eq!(h.state().session.active_id(), Some(ids[1]), "{why}");
            press(&mut h, Key::Enter);
        } else {
            tab_to(&mut h, "1.arw");
            press(&mut h, Key::Space);
            assert_eq!(h.state().session.active_id(), Some(ids[1]), "{why}");
            tab_to(&mut h, "Develop");
            press(&mut h, Key::Enter);
        }
        assert_eq!(h.state().session.module(), Module::Develop, "{why}");

        if preview {
            tab_to(&mut h, "Adjust");
            press(&mut h, Key::Enter);
        }
        tab_to(&mut h, "Exposure");
        press(&mut h, Key::ArrowRight);
        assert!(h.state().develop.working().exposure > 0., "{why}");
        assert_eq!(h.state().session.active_id(), Some(ids[1]), "{why}");
        undo(&mut h);
        assert_eq!(h.state().develop.working().exposure, 0., "{why}");
        redo(&mut h);
        press(&mut h, Key::Escape);

        tab_to(&mut h, "File");
        press(&mut h, Key::Enter);
        tab_to(&mut h, "Export…");
        press(&mut h, Key::Enter);
        assert!(h.state().export_flow.dialog.is_some(), "{why}");
        press(&mut h, Key::Escape);
        assert!(h.state().export_flow.dialog.is_none(), "{why}");

        tab_to(&mut h, if preview { "Back" } else { "Library" });
        press(&mut h, Key::Enter);
        assert_eq!(h.state().session.module(), Module::Library, "{why}");
    }
}

fn keyboard_settings(preview: bool) -> (App, AssetId) {
    let (app, id) = app_in_develop();
    let mut h = launch(app, preview);
    h.state_mut().open_settings_overlay();
    h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Keybindings;
    settle(&mut h);
    (h, id)
}

fn capture(h: &mut App) {
    let undo_key = if cfg!(target_os = "macos") {
        "Cmd+Z"
    } else {
        "Ctrl+Z"
    };
    focus(h, Role::Button, undo_key);
    press(h, Key::Enter);
}

fn chord(h: &App, id: &str) -> String {
    let overlay = h.state().overlays.settings.as_ref().expect("settings open");
    overlay
        .rows
        .iter()
        .find(|r| r.id == id)
        .unwrap()
        .chord
        .clone()
}

#[test]
fn escape_cancels_key_capture_before_it_closes_settings() {
    for preview in UIS {
        let (mut h, _) = keyboard_settings(preview);
        let before = chord(&h, "app.undo");
        capture(&mut h);
        press(&mut h, Key::Escape);
        assert_eq!(chord(&h, "app.undo"), before, "{}", name(preview));
        press(&mut h, Key::Escape);
        assert!(h.state().overlays.settings.is_none(), "{}", name(preview));
    }
}

#[test]
fn a_captured_shortcut_that_collides_is_refused_and_named() {
    for preview in UIS {
        let (mut h, _) = keyboard_settings(preview);
        capture(&mut h);
        press_with(&mut h, Key::A, Modifiers::COMMAND);
        assert!(!h.state_mut().apply_settings_overlay(), "{}", name(preview));
        let overlay = h.state().overlays.settings.as_ref().unwrap();
        let error = overlay.error.clone().unwrap_or_default();
        assert!(error.contains("app.select-all"), "{error}");
        let old = h
            .state()
            .settings_flow
            .keymap
            .binding_label(InputContext::App, Action::Undo);
        assert!(old.is_some_and(|label| label.ends_with('Z')), "{error}");
    }
}
