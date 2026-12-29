//! #535 and #556, driven through the whole app frame with real key events.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use crate::{Keymap, Module};
use egui::{Key, Modifiers, Rect};
use egui_kittest::kittest::Queryable;
use rpe_catalog::{ColorLabel, Flag};

fn library(n: usize) -> (App, Vec<AssetId>) {
    let (mut app, _) = app_with_photos(n);
    // Grid order, which is by file name, so 10 comes before 2.
    let ids = app.selection_order();
    app.settings_flow.keymap = Keymap::default();
    app.session.enter_module(Module::Library);
    let mut h = launch(app, false);
    // One photo selected, so the metadata panel has taken its width.
    h.state_mut().session.select_single(ids[0]);
    settle(&mut h);
    (h, ids)
}

/// Press `key` and return the photo that is then the only one selected.
fn go(h: &mut App, key: Key) -> AssetId {
    press(h, key);
    let session = &h.state().session;
    assert_eq!(session.selection(), [session.active_id().unwrap()]);
    session.active_id().unwrap()
}

/// Where the focused thumbnail is.
fn focused(h: &App) -> Rect {
    let id = h
        .ctx
        .memory(|m| m.focused())
        .expect("a thumbnail has focus");
    h.ctx.read_response(id).unwrap().rect
}

/// The number of thumbnails in the first row, found by walking it.
fn columns(h: &mut App, ids: &[AssetId]) -> usize {
    go(h, Key::Home);
    let top = focused(h).top();
    for (i, &id) in ids.iter().enumerate().skip(1) {
        assert_eq!(go(h, Key::ArrowRight), id);
        if focused(h).top() > top + 1. {
            return i;
        }
    }
    panic!("the photos fit in one row");
}

#[test]
fn arrows_move_the_selection_by_the_real_rows_and_stop_at_the_edges() {
    let (mut h, ids) = library(23);
    let cols = columns(&mut h, &ids);
    assert!(cols > 1, "{cols}");
    let last_row = (ids.len() - 1) / cols * cols;
    assert!(
        last_row + 1 < ids.len() && ids.len() < last_row + cols,
        "{cols}"
    );

    assert_eq!(go(&mut h, Key::Home), ids[0]);
    assert_eq!(go(&mut h, Key::ArrowLeft), ids[0]);
    assert_eq!(go(&mut h, Key::ArrowUp), ids[0]);
    let above = focused(&h);
    assert_eq!(go(&mut h, Key::ArrowDown), ids[cols]);
    let below = focused(&h);
    assert_eq!(below.center().x, above.center().x);
    assert!(below.top() > above.bottom());
    assert_eq!(go(&mut h, Key::ArrowUp), ids[0]);
    // Up on the first row keeps its column, and Left and Right cross rows.
    assert_eq!(go(&mut h, Key::ArrowRight), ids[1]);
    assert_eq!(go(&mut h, Key::ArrowUp), ids[1]);
    assert_eq!(go(&mut h, Key::ArrowDown), ids[cols + 1]);
    assert_eq!(go(&mut h, Key::Home), ids[0]);
    assert_eq!(go(&mut h, Key::ArrowDown), ids[cols]);
    assert_eq!(go(&mut h, Key::ArrowLeft), ids[cols - 1]);
    assert_eq!(go(&mut h, Key::ArrowRight), ids[cols]);
    assert_eq!(go(&mut h, Key::Home), ids[0]);

    // Down into the short last row stops at the last photo, and stays there.
    for &id in &ids[1..cols] {
        assert_eq!(go(&mut h, Key::ArrowRight), id);
    }
    for row in 1..=ids.len() / cols {
        let at = (row * cols + cols - 1).min(ids.len() - 1);
        assert_eq!(go(&mut h, Key::ArrowDown), ids[at]);
    }
    assert_eq!(go(&mut h, Key::ArrowDown), ids[ids.len() - 1]);
    assert_eq!(go(&mut h, Key::ArrowRight), ids[ids.len() - 1]);
    assert_eq!(go(&mut h, Key::ArrowLeft), ids[ids.len() - 2]);
}

#[test]
fn a_move_scrolls_its_photo_into_view() {
    let (mut h, ids) = library(90);
    let screen = h.ctx.content_rect();
    for (key, at) in [
        (Key::End, ids.len() - 1),
        (Key::Home, 0),
        (Key::PageDown, 0),
    ] {
        let id = go(&mut h, key);
        if key != Key::PageDown {
            assert_eq!(id, ids[at]);
        }
        assert!(
            screen.contains_rect(focused(&h)),
            "{key:?} {:?}",
            focused(&h)
        );
    }
    for _ in 0..12 {
        go(&mut h, Key::ArrowDown);
        assert!(screen.contains_rect(focused(&h)), "{:?}", focused(&h));
    }
}

#[test]
fn shift_arrows_extend_the_selection() {
    let (mut h, ids) = library(9);
    for _ in 0..2 {
        press_with(&mut h, Key::ArrowRight, Modifiers::SHIFT);
    }
    assert_eq!(h.state().session.selection(), &ids[0..3]);
    press_with(&mut h, Key::ArrowLeft, Modifiers::SHIFT);
    assert_eq!(h.state().session.selection(), &ids[0..2]);
    assert_eq!(go(&mut h, Key::ArrowRight), ids[2]);
    // Down and Up reach a whole row away.
    press_with(&mut h, Key::ArrowDown, Modifiers::SHIFT);
    let session = &h.state().session;
    let end = session.active_id().unwrap();
    let at = ids.iter().position(|&id| id == end).unwrap();
    assert!(at > 3, "{at}");
    assert_eq!(session.selection(), &ids[2..=at]);
    press_with(&mut h, Key::ArrowUp, Modifiers::SHIFT);
    assert_eq!(h.state().session.selection(), [ids[2]]);
}

#[test]
fn with_nothing_selected_arrows_start_at_the_top_and_end_at_the_bottom() {
    for (key, at) in [(Key::ArrowRight, 0), (Key::ArrowDown, 0), (Key::End, 8)] {
        let (mut app, ids) = app_with_photos(9);
        app.session.enter_module(Module::Library);
        app.session.select([]);
        app.session.set_cursor(None);
        let mut h = launch(app, false);
        assert_eq!(go(&mut h, key), ids[at], "{key:?}");
    }
}

#[test]
fn arrows_follow_a_tabbed_to_thumbnail_and_leave_other_controls_alone() {
    let (mut h, ids) = library(9);
    for _ in 0..100 {
        press(&mut h, Key::Tab);
        let found = h
            .query_all_by_label_contains("3.arw")
            .any(|n| egui_kittest::kittest::NodeT::accesskit_node(&n).is_focused());
        if found {
            break;
        }
    }
    assert_eq!(h.state().session.active_id(), Some(ids[0]), "Tab only");
    assert_eq!(go(&mut h, Key::ArrowRight), ids[4]);
    press(&mut h, Key::Space);
    assert_eq!(h.state().session.selection(), [ids[4]]);

    focus(&mut h, egui::accesskit::Role::Button, "Library");
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowDown);
    assert_eq!(h.state().session.selection(), [ids[4]]);
}

#[test]
fn keys_do_nothing_while_typing_or_in_a_menu() {
    let (mut h, ids) = library(9);
    let keys = [
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
        Key::End,
        Key::Num3,
        Key::Num6,
        Key::P,
    ];
    let unchanged = |h: &App| {
        assert_eq!(h.state().session.selection(), [ids[0]]);
        let cull = &h.state().asset(ids[0]).unwrap().cull;
        assert_eq!(
            (cull.rating, cull.flag, cull.label),
            (0, Flag::Unflagged, ColorLabel::None)
        );
    };
    // The tag field is the Library's text box.
    h.get_by_role(egui::accesskit::Role::TextInput).focus();
    settle(&mut h);
    assert!(h.ctx.text_edit_focused());
    keys.iter().for_each(|&k| press(&mut h, k));
    unchanged(&h);

    h.state_mut().tag_input = Default::default();
    press(&mut h, Key::Escape);
    click(&mut h, "File");
    assert!(egui::Popup::is_any_open(&h.ctx));
    keys.iter().for_each(|&k| press(&mut h, k));
    unchanged(&h);
}

#[test]
fn keys_do_nothing_behind_a_dialog() {
    type Open = fn(&mut RpeApp);
    let open: [(&str, Open); 4] = [
        ("Settings", RpeApp::open_settings_overlay),
        ("Export", RpeApp::open_export_dialog),
        ("Delete", RpeApp::open_delete_prompt),
        ("About", |app| app.overlays.about = true),
    ];
    for (name, open) in open {
        let (mut h, ids) = library(9);
        open(h.state_mut());
        settle(&mut h);
        assert!(!h.ctx.text_edit_focused(), "{name}");
        for key in [Key::ArrowRight, Key::End, Key::Num3, Key::Num6, Key::P] {
            press(&mut h, key);
        }
        assert_eq!(h.state().session.selection(), [ids[0]], "{name}");
        let cull = &h.state().asset(ids[0]).unwrap().cull;
        assert_eq!(
            (cull.rating, cull.flag, cull.label),
            (0, Flag::Unflagged, ColorLabel::None),
            "{name}"
        );
    }
}

#[test]
fn marks_apply_to_the_selection_and_one_undo_restores_each_value() {
    let (mut h, ids) = library(4);
    let app = h.state_mut();
    app.set_rating(ids[0], 1);
    app.set_rating(ids[2], 5);
    app.set_flag(ids[1], Flag::Reject);
    app.set_label(ids[3], ColorLabel::Red);
    let culls = |h: &App| -> Vec<_> {
        ids.iter()
            .map(|&id| h.state().asset(id).unwrap().cull.clone())
            .collect()
    };
    press_with(&mut h, Key::A, Modifiers::COMMAND);
    assert_eq!(h.state().session.selection_len(), 4);
    for key in [Key::Num3, Key::P, Key::Num8] {
        let before = culls(&h);
        press(&mut h, key);
        let after = culls(&h);
        for cull in &after {
            match key {
                Key::Num3 => assert_eq!(cull.rating, 3),
                Key::P => assert_eq!(cull.flag, Flag::Pick),
                _ => assert_eq!(cull.label, ColorLabel::Green),
            }
        }
        assert_eq!(h.state().session.selection_len(), 4, "no auto-advance");
        undo(&mut h);
        assert_eq!(culls(&h), before, "{key:?}");
        redo(&mut h);
        assert_eq!(culls(&h), after, "{key:?}");
        undo(&mut h);
    }
}

#[test]
fn marks_apply_to_one_selected_photo_only() {
    let (mut h, ids) = library(3);
    go(&mut h, Key::ArrowRight);
    for key in [Key::Num4, Key::X, Key::Num6] {
        press(&mut h, key);
    }
    let cull = |i: usize| h.state().asset(ids[i]).unwrap().cull.clone();
    assert_eq!(
        (cull(1).rating, cull(1).flag, cull(1).label),
        (4, Flag::Reject, ColorLabel::Red)
    );
    for other in [0, 2] {
        assert_eq!(cull(other).rating, 0);
        assert_eq!(cull(other).flag, Flag::Unflagged);
        assert_eq!(cull(other).label, ColorLabel::None);
    }
}

#[test]
fn a_key_rebound_by_the_user_marks_and_does_not_move() {
    let (mut h, ids) = library(4);
    h.state_mut().settings_flow.keymap =
        Keymap::from_config("develop.next-photo = None\ndevelop.rate-3 = ArrowRight\n").unwrap();
    press(&mut h, Key::ArrowRight);
    assert_eq!(h.state().session.selection(), [ids[0]]);
    assert_eq!(h.state().asset(ids[0]).unwrap().cull.rating, 3);
}

#[test]
fn an_empty_library_ignores_the_keys() {
    let mut app = RpeApp::new(rpe_catalog::Catalog::open_in_memory().unwrap());
    app.session.enter_module(Module::Library);
    let mut h = launch(app, false);
    for key in [Key::ArrowRight, Key::ArrowDown, Key::End, Key::Num3] {
        press(&mut h, key);
    }
    assert!(h.state().session.selection().is_empty());
}
