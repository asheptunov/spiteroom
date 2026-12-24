use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use egui::{accesskit::Role, Id, Key};
use egui_kittest::kittest::{NodeT, Queryable};
use rpe_catalog::Module;

fn focused(h: &App) -> Option<Id> {
    h.ctx.memory(|m| m.focused())
}

fn label(h: &App) -> String {
    let node = h.root().query_by(|n| n.is_focused());
    node.and_then(|n| n.accesskit_node().label())
        .unwrap_or_default()
}

fn open_file_menu(preview: bool) -> App {
    let (mut app, _) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    let mut h = launch(app, preview);
    click(&mut h, "File");
    assert!(egui::Popup::is_any_open(&h.ctx), "{}", name(preview));
    h
}

/// Undo and Redo are unavailable here, and photos lie behind the menu.
#[test]
fn arrows_walk_every_available_item_and_nothing_behind_the_menu() {
    for preview in UIS {
        let mut h = open_file_menu(preview);
        let mut walk = |key| {
            let mut seen = Vec::<String>::new();
            for _ in 0..30 {
                press(&mut h, key);
                assert!(egui::Popup::is_any_open(&h.ctx));
                let now = label(&h);
                assert!(!now.is_empty(), "{}: nothing focused", name(preview));
                if seen.first() == Some(&now) {
                    break;
                }
                assert!(!seen.contains(&now), "{}: {now} twice", name(preview));
                seen.push(now);
            }
            seen
        };
        let mut down = walk(Key::ArrowDown);
        assert!(down.iter().any(|l| l == "Export…"), "{down:?}");
        assert!(down.iter().any(|l| l.starts_with("Settings")), "{down:?}");
        assert!(!down.iter().any(|l| l == "Undo" || l == "Redo"), "{down:?}");
        let mut up = walk(Key::ArrowUp);
        down.sort();
        up.sort();
        assert_eq!(up, down, "{}", name(preview));
    }
}

#[test]
fn a_menu_closed_with_escape_gives_the_arrows_back() {
    let mut h = launch(app_with_photos(3).0, false);
    click(&mut h, "File");
    press(&mut h, Key::ArrowDown);
    assert!(focused(&h).is_some());
    press(&mut h, Key::Escape);
    let before = h.state().session.active_id();
    let button = focused(&h);
    h.ctx
        .memory_mut(|m| button.into_iter().for_each(|id| m.surrender_focus(id)));
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    assert_ne!(h.state().session.active_id(), before);
}

#[test]
fn enter_uses_the_item_reached_with_arrows() {
    for preview in UIS {
        let mut h = open_file_menu(preview);
        while !label(&h).starts_with("Settings") {
            press(&mut h, Key::ArrowUp);
        }
        press(&mut h, Key::Enter);
        assert!(h.state().overlays.settings.is_some(), "{}", name(preview));
        assert!(h.query_by_role_and_label(Role::Button, "Export…").is_none());
    }
}
