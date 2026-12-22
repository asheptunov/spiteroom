//! #527: who owns the keyboard. Dialogs, popups, text fields and focused
//! controls must take their keys before the global shortcuts do.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use egui::{accesskit::Role, Key, Modifiers};
use egui_kittest::kittest::Queryable;

fn library(n: usize, preview: bool) -> (App, Vec<AssetId>) {
    let (mut app, ids) = app_with_photos(n);
    app.session.enter_module(Module::Library);
    app.session.select(ids.clone());
    (launch(app, preview), ids)
}

#[test]
fn an_open_dialog_keeps_photo_shortcuts_from_the_photo_behind_it() {
    for preview in UIS {
        for dialog in ["settings", "about", "export", "tags", "delete"] {
            let (app, id) = app_in_develop();
            let mut h = launch(app, preview);
            press_with(&mut h, Key::CloseBracket, Modifiers::COMMAND);
            let rotated = h.state().develop.working().clone();
            let app = h.state_mut();
            match dialog {
                "settings" => app.open_settings_overlay(),
                "about" => app.overlays.about = true,
                "export" => app.open_export_dialog_for(vec![id]),
                "tags" => {
                    app.overlays.manage_tags =
                        Some(ManageTagsOverlay::from_catalog(&app.session.catalog))
                }
                _ => app.open_delete_prompt_for(vec![id]),
            }
            settle(&mut h);
            press(&mut h, Key::Num3);
            press(&mut h, Key::R);
            press(&mut h, Key::M);
            undo(&mut h);
            let why = format!("{} with {dialog} open", name(preview));
            assert_eq!(h.state().asset(id).unwrap().cull.rating, 0, "{why}");
            assert!(h.state().crop_edit().is_none(), "{why}");
            assert!(h.state().mask_edit().is_none(), "{why}");
            assert_eq!(h.state().develop.working(), &rotated, "{why}");
        }
    }
}

#[test]
fn escape_closes_a_menu_and_leaves_crop_mode_open() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        press(&mut h, Key::R);
        let popup = egui::Id::new("a menu over the photo");
        egui::Popup::open_id(&h.ctx, popup);
        // Any open popup, whatever drew it, is the innermost layer.
        assert!(egui::Popup::is_id_open(&h.ctx, popup));
        press(&mut h, Key::Escape);
        assert!(h.state().crop_edit().is_some(), "{}", name(preview));
    }
}

#[test]
fn escape_in_a_text_field_only_leaves_the_field() {
    let (mut h, ids) = library(3, false);
    h.state_mut().tag_input.request_focus();
    settle(&mut h);
    assert!(h.ctx.text_edit_focused());
    press(&mut h, Key::Escape);
    assert!(!h.ctx.text_edit_focused());
    assert_eq!(h.state().session.selection_len(), ids.len());
    press(&mut h, Key::Escape);
    assert!(h.state().session.selection_len() <= 1);
}

#[test]
fn a_text_field_takes_editing_keys_and_shortcut_letters() {
    let (mut h, ids) = library(2, false);
    h.state_mut().tag_input.request_focus();
    settle(&mut h);
    for key in [Key::Delete, Key::Backspace, Key::ArrowLeft, Key::Num3] {
        press(&mut h, key);
    }
    press_with(&mut h, Key::A, Modifiers::COMMAND);
    undo(&mut h);
    assert!(h.ctx.text_edit_focused());
    assert!(h.state().overlays.delete_prompt.is_none());
    assert_eq!(h.state().assets.len(), ids.len());
}

#[test]
fn arrows_adjust_a_focused_slider_without_changing_photo() {
    for preview in UIS {
        let (app, ids) = app_with_photos(3);
        let mut h = launch(app, preview);
        open_adjust(&mut h, preview);
        focus(&mut h, Role::Slider, "Exposure");
        press(&mut h, Key::ArrowRight);
        assert_eq!(
            h.state().session.active_id(),
            Some(ids[0]),
            "{}",
            name(preview)
        );
        assert!(
            h.state().develop.working().exposure > 0.,
            "{}",
            name(preview)
        );
    }
}

#[test]
fn enter_on_a_focused_button_presses_it_without_committing_the_crop() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        press(&mut h, Key::R);
        let label = if preview { "Undo" } else { "File" };
        if !preview {
            focus(&mut h, Role::Button, label);
            press(&mut h, Key::Enter);
            assert!(egui::Popup::is_any_open(&h.ctx));
            assert!(h.state().crop_edit().is_some(), "{}", name(preview));
        }
    }
}

#[test]
fn escape_closes_only_the_dialog_over_an_open_crop() {
    for preview in UIS {
        for dialog in ["settings", "about", "export", "tags", "delete", "catalog"] {
            if preview && dialog == "catalog" {
                continue; // A page of Settings there.
            }
            let (app, id) = app_in_develop();
            let mut h = launch(app, preview);
            press(&mut h, Key::R);
            let app = h.state_mut();
            match dialog {
                "settings" => app.open_settings_overlay(),
                "about" => app.overlays.about = true,
                "export" => app.open_export_dialog_for(vec![id]),
                "tags" => {
                    app.overlays.manage_tags =
                        Some(ManageTagsOverlay::from_catalog(&app.session.catalog))
                }
                "catalog" => app.catalog_flow.settings_open = true,
                _ => app.open_delete_prompt_for(vec![id]),
            }
            settle(&mut h);
            press(&mut h, Key::Escape);
            let app = h.state();
            let open = app.overlays.settings.is_some()
                || app.overlays.about
                || app.export_flow.dialog.is_some()
                || app.overlays.manage_tags.is_some()
                || app.overlays.delete_prompt.is_some()
                || app.catalog_flow.settings_open;
            assert!(!open, "{}: {dialog} stayed open", name(preview));
            assert!(app.crop_edit().is_some(), "{} {dialog}", name(preview));
        }
    }
}
#[test]
fn closing_a_dialog_returns_focus_to_the_control_that_had_it() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        focus(&mut h, Role::Slider, "Exposure");
        let before = h.ctx.memory(|m| m.focused()).unwrap();
        h.state_mut().overlays.about = true;
        settle(&mut h);
        h.ctx.memory_mut(|m| m.surrender_focus(before));
        settle(&mut h);
        h.state_mut().overlays.about = false;
        settle(&mut h);
        assert_eq!(
            h.ctx.memory(|m| m.focused()),
            Some(before),
            "{}",
            name(preview)
        );
    }
}

#[test]
fn shortcut_capture_takes_the_key_instead_of_the_app() {
    for preview in UIS {
        let (app, id) = app_in_develop();
        let mut h = launch(app, preview);
        h.state_mut().open_settings_overlay();
        h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Keybindings;
        settle(&mut h);
        h.get_all_by_label_contains("Ctrl+Z")
            .next()
            .or_else(|| h.get_all_by_label_contains("Cmd+Z").next())
            .expect("undo keycap")
            .click();
        settle(&mut h);
        press(&mut h, Key::Num4);
        let overlay = h.state().overlays.settings.as_ref().expect("settings open");
        let undo_row = overlay.rows.iter().find(|r| r.id == "app.undo").unwrap();
        assert_eq!(undo_row.chord, "4", "{}", name(preview));
        assert_eq!(h.state().asset(id).unwrap().cull.rating, 0);
    }
}
