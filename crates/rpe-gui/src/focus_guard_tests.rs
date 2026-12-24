//! The test harness builds the same accessibility tree a screen reader does, so
//! a focused control missing from it panics here too.
use crate::a11y_harness::*;
use crate::smoke_helpers::app_in_develop;
use crate::SettingsTab;
use egui::{accesskit::Role, Id};
use egui_kittest::Harness;
use rpe_catalog::Module;

#[test]
fn switching_interfaces_from_settings_survives_a_screen_reader() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        focus(&mut h, Role::Slider, "Exposure");
        if preview {
            focus(&mut h, Role::Button, "Adjust");
        }
        h.state_mut().open_settings_overlay();
        h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
        settle(&mut h);
        focus(&mut h, Role::Button, "Cancel");
        click(
            &mut h,
            if preview {
                "Switch to Classic UI"
            } else {
                "Try New UI"
            },
        );
        settle(&mut h);
        assert_eq!(crate::v2::enabled(&h.ctx), !preview);
        assert!(h.state().overlays.settings.is_none(), "{}", name(preview));
    }
}

#[test]
fn closing_a_dialog_whose_control_is_gone_leaves_nothing_focused() {
    for preview in UIS {
        let mut h = launch(app_in_develop().0, preview);
        open_adjust(&mut h, preview);
        focus(&mut h, Role::Slider, "Exposure");
        let slider = h.ctx.memory(|m| m.focused()).unwrap();
        h.state_mut().overlays.about = true;
        settle(&mut h);
        h.ctx.memory_mut(|m| m.surrender_focus(slider));
        settle(&mut h);
        h.state_mut().session.enter_module(Module::Library);
        h.state_mut().overlays.about = false;
        settle(&mut h);
        assert_ne!(
            h.ctx.memory(|m| m.focused()),
            Some(slider),
            "{}",
            name(preview)
        );
    }
}

/// A field drawn only while `shown`, focused by code during a frame.
#[derive(Default)]
struct Late {
    shown: bool,
    request: bool,
}

fn late_field() -> (Harness<'static, Late>, Id) {
    let id = Id::new("late field");
    let mut h = Harness::new_ui_state(
        move |ui, state: &mut Late| {
            if state.shown {
                let mut text = String::new();
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
            }
            if std::mem::take(&mut state.request) {
                ui.memory_mut(|m| m.request_focus(id));
            }
        },
        Late::default(),
    );
    crate::configure_egui(&h.ctx);
    h.run_steps(2);
    (h, id)
}

#[test]
fn a_control_drawn_one_frame_after_it_was_focused_keeps_focus() {
    let (mut h, id) = late_field();
    h.state_mut().request = true;
    h.step();
    h.state_mut().shown = true;
    h.run_steps(3);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(id));
}

#[test]
fn a_control_that_never_appears_is_forgotten() {
    let (mut h, _) = late_field();
    h.state_mut().request = true;
    h.run_steps(4);
    assert!(h.ctx.memory(|m| m.focused()).is_none());
    h.state_mut().shown = true;
    h.run_steps(2);
    assert!(h.ctx.memory(|m| m.focused()).is_none());
}
