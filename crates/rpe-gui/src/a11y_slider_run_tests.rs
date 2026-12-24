//! #600: a run of keyboard changes to one slider is one undo step and one
//! History entry, and nothing pending is ever lost. Both interfaces.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use egui::accesskit::{Action as Ax, ActionRequest, Role};
use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};

fn exposure(h: &App) -> f32 {
    h.state().develop.working().exposure
}

fn saved(h: &App, id: AssetId) -> f32 {
    let catalog = &h.state().session.catalog;
    catalog.get(id).unwrap().unwrap().develop.exposure
}

fn steps(h: &App) -> [usize; 2] {
    let develop = &h.state().develop;
    [develop.history.undo.len(), develop.develop_history.len()]
}

fn on_slider(preview: bool, app: RpeApp) -> App {
    let mut h = launch(app, preview);
    open_adjust(&mut h, preview);
    focus(&mut h, Role::Slider, "Exposure");
    h
}

/// Separate presses a quarter of a second apart, without waiting afterwards.
fn taps(h: &mut App, key: Key, times: usize) {
    for _ in 0..times {
        for pressed in [true, false] {
            h.event(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        h.step();
    }
}

fn hold(h: &mut App, key: Key, frames: usize) {
    for frame in 0..frames {
        h.event(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: frame > 0,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    h.event(Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

#[test]
fn repeated_arrow_presses_are_one_step_and_one_history_entry() {
    for preview in UIS {
        let (app, id) = app_in_develop();
        let mut h = on_slider(preview, app);
        let before = steps(&h);
        taps(&mut h, Key::ArrowRight, 8);
        let value = exposure(&h);
        assert!(value > 0., "{}", name(preview));
        assert_eq!(steps(&h), before, "{}: saved mid-run", name(preview));
        settle(&mut h);
        assert_eq!(steps(&h), before.map(|n| n + 1), "{}", name(preview));
        assert_eq!(saved(&h, id), value, "{}", name(preview));
        undo(&mut h);
        assert_eq!(exposure(&h), 0., "{}", name(preview));
        redo(&mut h);
        assert_eq!(exposure(&h), value, "{}", name(preview));
    }
}

#[test]
fn a_held_arrow_key_is_one_step_however_long_it_is_held() {
    for preview in UIS {
        let (app, _) = app_in_develop();
        let mut h = on_slider(preview, app);
        let before = steps(&h);
        hold(&mut h, Key::ArrowRight, 20);
        settle(&mut h);
        assert_eq!(steps(&h), before.map(|n| n + 1), "{}", name(preview));
    }
}

#[test]
fn a_pause_or_another_control_starts_a_new_step() {
    for preview in UIS {
        let (app, _) = app_in_develop();
        let mut h = on_slider(preview, app);
        let before = steps(&h);
        taps(&mut h, Key::ArrowRight, 2);
        settle(&mut h);
        let first = exposure(&h);
        taps(&mut h, Key::ArrowRight, 2);
        focus(&mut h, Role::Slider, "Contrast");
        assert_eq!(steps(&h), before.map(|n| n + 2), "{}", name(preview));
        taps(&mut h, Key::ArrowRight, 2);
        focus(&mut h, Role::Slider, "Exposure");
        assert_eq!(steps(&h), before.map(|n| n + 3), "{}", name(preview));
        undo(&mut h);
        assert_eq!(h.state().develop.working().contrast, 0.);
        assert!(exposure(&h) > first, "{}", name(preview));
        undo(&mut h);
        assert_eq!(exposure(&h), first, "{}", name(preview));
        undo(&mut h);
        assert_eq!(exposure(&h), 0., "{}", name(preview));
    }
}

#[test]
fn undo_in_the_middle_of_a_run_takes_the_whole_run_back() {
    for preview in UIS {
        let (app, id) = app_in_develop();
        let mut h = on_slider(preview, app);
        taps(&mut h, Key::ArrowRight, 3);
        let value = exposure(&h);
        assert_eq!(timeline::available(h.state()), [true, false]);
        undo(&mut h);
        assert_eq!(exposure(&h), 0., "{}", name(preview));
        assert_eq!(saved(&h, id), 0., "{}", name(preview));
        redo(&mut h);
        assert_eq!(saved(&h, id), value, "{}", name(preview));
    }
}

#[test]
fn switching_photo_mid_run_saves_the_value() {
    for preview in UIS {
        let (app, ids) = app_with_photos(2);
        let mut h = on_slider(preview, app);
        taps(&mut h, Key::ArrowRight, 3);
        let value = exposure(&h);
        h.state_mut().session.set_active(ids[1]);
        settle(&mut h);
        assert_eq!(saved(&h, ids[0]), value, "{}", name(preview));
        assert_eq!(saved(&h, ids[1]), 0., "{}", name(preview));
        assert_eq!(exposure(&h), 0., "{}", name(preview));
    }
}

#[test]
fn switching_version_mid_run_saves_the_value() {
    for preview in UIS {
        let (app, _) = app_in_develop();
        let mut h = on_slider(preview, app);
        let primary = h.state().develop.working_version.unwrap();
        taps(&mut h, Key::ArrowRight, 3);
        let value = exposure(&h);
        h.state_mut().create_version();
        settle(&mut h);
        assert_eq!(exposure(&h), value, "{}: the copy", name(preview));
        h.state_mut().select_version(primary);
        settle(&mut h);
        assert_eq!(exposure(&h), value, "{}: the source", name(preview));
    }
}

/// A click, Export, leaving the editor, another window and closing
/// the app all save at once, without waiting out the pause.
#[test]
fn anything_else_saves_the_pending_value_first() {
    for preview in UIS {
        for way in ["click", "export", "leave", "window", "close"] {
            let (app, id) = app_in_develop();
            let mut h = on_slider(preview, app);
            taps(&mut h, Key::ArrowRight, 2);
            let value = exposure(&h);
            assert_eq!(saved(&h, id), 0.);
            match way {
                "click" => {
                    let pos = egui::pos2(2., 2.);
                    h.event(Event::PointerButton {
                        pos,
                        pressed: true,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    });
                }
                // No photos, so no file picker: only the save comes first.
                "export" => {
                    let ctx = h.ctx.clone();
                    h.state_mut()
                        .start_export(&ctx, &[], ExportFormat::Jpeg { quality: 90 }, None);
                }
                "leave" => h.state_mut().session.enter_module(Module::Library),
                "window" => h.event(Event::WindowFocused(false)),
                _ => {
                    let root = egui::ViewportId::ROOT;
                    let viewport = h.input_mut().viewports.get_mut(&root).unwrap();
                    viewport.events.push(egui::ViewportEvent::Close);
                }
            }
            h.step();
            assert_eq!(saved(&h, id), value, "{} {way}", name(preview));
        }
    }
}

#[test]
fn screen_reader_increments_in_a_row_are_one_step() {
    for preview in UIS {
        let (app, _) = app_in_develop();
        let mut h = launch(app, preview);
        open_adjust(&mut h, preview);
        let before = steps(&h);
        for _ in 0..3 {
            let (target_node, target_tree) = {
                let node = h.get_by_role_and_label(Role::Slider, "Exposure");
                node.accesskit_node().locate()
            };
            h.event(Event::AccessKitActionRequest(ActionRequest {
                action: Ax::Increment,
                target_tree,
                target_node,
                data: None,
            }));
            h.step();
        }
        assert!(exposure(&h) > 0., "{}", name(preview));
        settle(&mut h);
        assert_eq!(steps(&h), before.map(|n| n + 1), "{}", name(preview));
    }
}

#[test]
fn typing_in_the_number_field_is_one_step() {
    for preview in UIS {
        let (app, id) = app_in_develop();
        let mut h = on_slider(preview, app);
        let before = steps(&h);
        press(&mut h, Key::Tab);
        assert!(h.ctx.text_edit_focused(), "{}", name(preview));
        press_with(&mut h, Key::A, Modifiers::COMMAND);
        for text in ["1", ".", "5"] {
            h.event(Event::Text(text.into()));
            h.step();
        }
        assert_eq!(exposure(&h), 1.5, "{}", name(preview));
        assert_eq!(steps(&h), before, "{}: saved mid-run", name(preview));
        press(&mut h, Key::Enter);
        assert_eq!(steps(&h), before.map(|n| n + 1), "{}", name(preview));
        assert_eq!(saved(&h, id), 1.5, "{}", name(preview));
    }
}
