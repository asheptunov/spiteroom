//! #602: the keyboard position and the selection are separate, in the Gallery
//! and in the Photos lens. These drive the whole app with real keys.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use egui::{accesskit::Role, Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::{NodeT, Queryable};

const CTRL: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;

/// The app in the New UI gallery, with nothing selected yet. `ids` come back
/// in the order the gallery shows them.
fn gallery(n: usize) -> (App, Vec<AssetId>) {
    let (mut app, _) = app_with_photos(n.max(1));
    app.session.enter_module(Module::Library);
    app.session.select([]);
    app.session.set_cursor(None);
    if n == 0 {
        app = RpeApp::new(Catalog::open_in_memory().unwrap());
    }
    let ids = app.selection_order();
    (launch(app, true), ids)
}

fn cursor(h: &App) -> Option<AssetId> {
    h.state().session.cursor()
}

fn selection(h: &App) -> Vec<AssetId> {
    let mut ids = h.state().session.selection().to_vec();
    let order = h.state().selection_order();
    ids.sort_by_key(|id| order.iter().position(|x| x == id));
    ids
}

fn rating(h: &App, id: AssetId) -> u8 {
    h.state()
        .session
        .catalog
        .get(id)
        .unwrap()
        .unwrap()
        .cull
        .rating
}

fn columns(h: &App) -> usize {
    h.state().review.grid.cols
}

/// A tile by photo name, whatever its role or how its marks are read out.
fn names(label: Option<String>, role: Role, name: &str) -> bool {
    label.is_some_and(|l| {
        l == name && role != Role::Label
            || l.starts_with(&format!("{name} "))
            || l.starts_with(&format!("{name},"))
    })
}

fn file(h: &App, id: AssetId) -> String {
    h.state().asset(id).unwrap().display_name()
}

fn tile(h: &App, id: AssetId) -> egui::Pos2 {
    let name = file(h, id);
    h.get_by(|n| names(n.label(), n.role(), &name))
        .rect()
        .center()
}

/// Whether keyboard focus, which a screen reader follows, is on `id`'s tile.
fn focused_on(h: &App, id: AssetId) -> bool {
    let name = file(h, id);
    h.query_by(|n| n.is_focused() && names(n.label(), n.role(), &name))
        .is_some()
}

#[track_caller]
fn at(h: &App, id: AssetId, selected: &[AssetId]) {
    let sorted = |mut ids: Vec<AssetId>| {
        ids.sort_unstable();
        ids
    };
    assert_eq!(
        (cursor(h), sorted(selection(h))),
        (Some(id), sorted(selected.to_vec()))
    );
    assert!(focused_on(h, id), "focus is not on {}", file(h, id));
}

fn click_with(h: &mut App, pos: egui::Pos2, modifiers: Modifiers) {
    h.input_mut().modifiers = modifiers;
    h.event(Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers,
        });
        h.step();
    }
    h.input_mut().modifiers = Modifiers::NONE;
    // Longer than the double-click window, so clicks do not pair up.
    h.run_steps(40);
}

#[test]
fn number_flag_and_label_keys_act_on_the_selection_or_the_cursor() {
    let (mut h, ids) = gallery(5);
    press(&mut h, Key::Num3);
    assert!(ids.iter().all(|&id| rating(&h, id) == 0), "no position yet");

    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Num3);
    assert_eq!(rating(&h, ids[0]), 3);

    press_with(&mut h, Key::A, CTRL);
    press(&mut h, Key::Num4);
    press(&mut h, Key::P);
    press(&mut h, Key::Num6);
    for &id in &ids {
        let cull = h.state().asset(id).unwrap().cull.clone();
        assert_eq!(
            (cull.rating, cull.flag, cull.label),
            (4, Flag::Pick, ColorLabel::Red)
        );
    }

    press(&mut h, Key::Escape);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Escape);
    press(&mut h, Key::Num2);
    press(&mut h, Key::X);
    assert!(selection(&h).is_empty());
    for &id in &ids {
        let cull = &h.state().asset(id).unwrap().cull;
        let hit = id == ids[1];
        assert_eq!(cull.rating, if hit { 2 } else { 4 });
        assert_eq!(cull.flag, if hit { Flag::Reject } else { Flag::Pick });
    }
}

#[test]
fn delete_and_export_use_the_cursor_photo_when_nothing_is_selected() {
    let (mut h, ids) = gallery(5);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Escape);
    press_with(&mut h, Key::ArrowRight, CTRL);
    at(&h, ids[1], &[]);
    assert_eq!(h.state().cull_targets(), [ids[1]]);
    press(&mut h, Key::Delete);
    let prompt = h.state_mut().overlays.delete_prompt.take();
    assert_eq!(prompt.expect("no confirmation").ids, [ids[1]]);

    // A selection wins over a cursor somewhere else.
    h.state_mut().session.select(ids[2..4].to_vec());
    h.state_mut().session.set_cursor(Some(ids[0]));
    assert_eq!(h.state().cull_targets(), ids[2..4]);
}

#[test]
fn keys_stay_out_of_text_fields_and_work_past_a_focused_button() {
    let (mut h, ids) = gallery(3);
    press(&mut h, Key::ArrowRight);
    // The tag field lives in the Properties lens.
    crate::v2::lenses::restore(
        &h.ctx,
        crate::v2::lenses::Options {
            auto_pin: true,
            ..Default::default()
        },
    );
    click(&mut h, "Properties");
    press(&mut h, Key::T);
    assert!(h.ctx.text_edit_focused());
    press(&mut h, Key::Num3);
    press(&mut h, Key::ArrowRight);
    assert_eq!(rating(&h, ids[0]), 0);
    assert_eq!(cursor(&h), Some(ids[0]));

    press(&mut h, Key::Escape);
    let lens = h.get_by_role_and_label(Role::Button, "Filter");
    lens.focus();
    settle(&mut h);
    press(&mut h, Key::Num5);
    assert_eq!(rating(&h, ids[0]), 5);
}

#[test]
fn moving_the_cursor_never_changes_the_selection() {
    let (mut h, ids) = gallery(30);
    let cols = columns(&h);
    assert!((2..15).contains(&cols), "{cols} columns");
    press(&mut h, Key::ArrowRight);
    at(&h, ids[0], &[]);
    press(&mut h, Key::ArrowRight);
    at(&h, ids[1], &[]);
    // Shift takes the photo it starts from as well.
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[3], &ids[1..4]);
    press_with(&mut h, Key::ArrowLeft, SHIFT);
    at(&h, ids[2], &ids[1..3]);

    // Off the selection, back onto it and through it, with and without Ctrl.
    for held in [Modifiers::NONE, CTRL] {
        for (key, to) in [
            (Key::ArrowRight, 3),
            (Key::ArrowRight, 4),
            (Key::ArrowLeft, 3),
            (Key::ArrowLeft, 2),
            (Key::ArrowLeft, 1),
            (Key::ArrowLeft, 0),
            (Key::ArrowDown, cols),
            (Key::ArrowUp, 0),
            (Key::End, 29),
            (Key::Home, 0),
            (Key::ArrowRight, 1),
            (Key::ArrowRight, 2),
        ] {
            press_with(&mut h, key, held);
            at(&h, ids[to], &ids[1..3]);
        }
    }
    // A new Shift range starts at the cursor and replaces the old one.
    for _ in 0..4 {
        press(&mut h, Key::ArrowRight);
    }
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[7], &ids[6..8]);
}

#[test]
fn space_adds_and_removes_one_photo_at_a_time() {
    for held in [Modifiers::NONE, CTRL] {
        let (mut h, ids) = gallery(12);
        for i in 0..6 {
            press(&mut h, Key::ArrowRight);
            if i % 2 == 0 {
                press_with(&mut h, Key::Space, held);
            }
        }
        at(&h, ids[5], &[ids[0], ids[2], ids[4]]);
        for _ in 0..3 {
            press(&mut h, Key::ArrowLeft);
        }
        press_with(&mut h, Key::Space, held);
        at(&h, ids[2], &[ids[0], ids[4]]);
        press_with(&mut h, Key::Space, held);
        at(&h, ids[2], &[ids[0], ids[4], ids[2]]);
    }
}

#[test]
fn ctrl_shift_arrows_add_and_remove_separate_runs() {
    let (mut h, ids) = gallery(30);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    for _ in 0..3 {
        press(&mut h, Key::ArrowRight);
    }
    // Starting on an unselected photo adds, and can be taken back.
    for _ in 0..3 {
        press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    }
    at(
        &h,
        ids[7],
        &[ids[0], ids[1], ids[4], ids[5], ids[6], ids[7]],
    );
    press_with(&mut h, Key::ArrowLeft, CTRL | SHIFT);
    at(&h, ids[6], &[ids[0], ids[1], ids[4], ids[5], ids[6]]);
    // A run that grows back over other selected photos leaves them selected.
    press_with(&mut h, Key::Home, CTRL | SHIFT);
    at(&h, ids[0], &[ids[0], ids[1], ids[2], ids[3], ids[4]]);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    at(&h, ids[3], &[ids[0], ids[1], ids[3], ids[4]]);

    // Starting on a selected photo removes.
    press_with(&mut h, Key::A, CTRL);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    let mut left = ids.clone();
    left.drain(3..6);
    at(&h, ids[5], &left);
    press_with(&mut h, Key::ArrowLeft, CTRL | SHIFT);
    let mut left = ids.clone();
    left.drain(3..5);
    at(&h, ids[4], &left);
    // Space then a run does the same thing Space did.
    press_with(&mut h, Key::Home, Modifiers::NONE);
    press(&mut h, Key::Space);
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    left.drain(..2);
    at(&h, ids[1], &left);
}

#[test]
fn home_end_and_page_keys_follow_the_same_modifiers() {
    let (mut h, ids) = gallery(200);
    let cols = columns(&h);
    press(&mut h, Key::End);
    at(&h, ids[199], &[]);
    press(&mut h, Key::Home);
    at(&h, ids[0], &[]);
    press(&mut h, Key::PageDown);
    let page = h.state().review.grid.page;
    assert!(page > 1);
    at(&h, ids[page * cols], &[]);
    press_with(&mut h, Key::PageUp, SHIFT);
    at(&h, ids[0], &ids[..page * cols + 1]);
    press_with(&mut h, Key::End, CTRL);
    at(&h, ids[199], &ids[..page * cols + 1]);
}

#[test]
fn short_last_rows_and_tiny_galleries_stay_in_bounds() {
    let cols = columns(&gallery(30).0);
    // Two full rows and a last row of two.
    let n = cols * 2 + 2;
    let (mut h, short) = gallery(n);
    press(&mut h, Key::Home);
    for _ in 0..cols * 2 - 1 {
        press(&mut h, Key::ArrowRight);
    }
    press(&mut h, Key::ArrowDown);
    at(&h, short[n - 1], &[]);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::ArrowRight);
    at(&h, short[n - 1], &[]);

    let (mut one, ids) = gallery(1);
    for key in [Key::ArrowDown, Key::End, Key::PageDown, Key::ArrowLeft] {
        press(&mut one, key);
        at(&one, ids[0], &[]);
    }
    press_with(&mut one, Key::ArrowUp, SHIFT);
    at(&one, ids[0], &ids);
    press(&mut one, Key::Escape);
    press_with(&mut one, Key::ArrowUp, CTRL | SHIFT);
    at(&one, ids[0], &ids);

    let (mut none, _) = gallery(0);
    for key in [Key::ArrowDown, Key::Space, Key::Enter, Key::Num3, Key::End] {
        press(&mut none, key);
        press_with(&mut none, key, SHIFT);
    }
    press_with(&mut none, Key::A, CTRL);
    assert_eq!((cursor(&none), selection(&none)), (None, vec![]));
}

#[test]
fn escape_and_select_all_keep_the_cursor() {
    let (mut h, ids) = gallery(6);
    for _ in 0..3 {
        press(&mut h, Key::ArrowRight);
    }
    press(&mut h, Key::Space);
    at(&h, ids[2], &ids[2..3]);
    press(&mut h, Key::Escape);
    at(&h, ids[2], &[]);
    press_with(&mut h, Key::A, CTRL);
    at(&h, ids[2], &ids);
    assert_eq!(h.state().session.active_id(), Some(ids[2]));
    press(&mut h, Key::ArrowRight);
    at(&h, ids[3], &ids);
    press(&mut h, Key::Escape);
    at(&h, ids[3], &[]);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[4], &ids[3..5]);
}

#[test]
fn tab_focus_and_the_cursor_are_one_position() {
    let (mut h, ids) = gallery(6);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Space);
    press(&mut h, Key::Tab);
    at(&h, ids[1], &ids[..1]);
    press(&mut h, Key::Space);
    at(&h, ids[1], &ids[..2]);
    // Tab moves the start of the next range too.
    press(&mut h, Key::Tab);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[3], &ids[2..4]);
}

#[test]
fn enter_keeps_a_selection_that_holds_the_cursor() {
    let (mut h, ids) = gallery(6);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().session.module(), Module::Develop);
    assert_eq!(h.state().session.active_id(), Some(ids[2]));
    assert_eq!(selection(&h), ids[..3]);
    press(&mut h, Key::Num2);
    assert_eq!(rating(&h, ids[0]), 2);
    assert_eq!(rating(&h, ids[3]), 0);

    click(&mut h, "Back");
    at(&h, ids[2], &ids[..3]);
}

#[test]
fn a_photo_opened_outside_the_selection_is_marked_alone_and_keeps_it() {
    let (mut h, ids) = gallery(8);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Enter);
    let app = h.state();
    assert_eq!(app.session.module(), Module::Develop);
    assert_eq!(app.session.active_id(), Some(ids[4]));
    assert_eq!(selection(&h), ids[..3]);
    // Marks, Delete and Export all mean the photo on screen.
    assert_eq!(app.cull_targets(), [ids[4]]);
    press(&mut h, Key::Num2);
    press(&mut h, Key::ArrowRight);
    assert_eq!(shown(&h), Some(ids[5]));
    press(&mut h, Key::Num3);
    let rated = |h: &App| ids.iter().map(|&id| rating(h, id)).collect::<Vec<_>>();
    assert_eq!(rated(&h), [0, 0, 0, 0, 2, 3, 0, 0]);
    click(&mut h, "Back");
    at(&h, ids[5], &ids[..3]);
    // Back in the gallery the selection counts, wherever the cursor is.
    press(&mut h, Key::Num4);
    assert_eq!(rated(&h), [4, 4, 4, 0, 2, 3, 0, 0]);
}

#[test]
fn a_kept_selection_survives_a_restart_with_another_photo_open() {
    let (mut h, ids) = gallery(6);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press(&mut h, Key::End);
    press(&mut h, Key::Enter);
    let app = h.state_mut();
    crate::catalog_flow::save_library(app).unwrap();
    app.session.enter_module(Module::Library);
    app.session.select([]);
    app.session.set_cursor(None);
    crate::catalog_flow::restore_library(app);
    assert_eq!((cursor(&h), selection(&h)), (Some(ids[5]), ids[..2].into()));
    assert!(ids[..2].contains(&shown(&h).unwrap()));
}

#[test]
fn classic_ui_has_no_cursor_and_replaces_the_selection_as_before() {
    let (app, ids) = app_with_photos(4);
    let mut h = launch(app, false);
    let app = h.state_mut();
    app.session.enter_module(Module::Library);
    app.session.select([]);
    app.session.toggle_selected(ids[1]);
    app.session.toggle_selected(ids[1]);
    settle(&mut h);
    assert!(h.state().cull_targets().is_empty());
    press(&mut h, Key::Delete);
    assert!(h.state().overlays.delete_prompt.is_none());

    // Stepping an open photo out of a selection still replaces it.
    let app = h.state_mut();
    app.session.select(ids[..2].to_vec());
    app.session.enter_module(Module::Develop);
    app.session.set_active(ids[1]);
    app.navigate(1);
    let order = h.state().visible_asset_ids();
    let next = order.iter().position(|&id| id == ids[1]).unwrap() + 1;
    assert_eq!(selection(&h), order[next..next + 1]);
}

#[test]
fn enter_with_nothing_selected_opens_the_cursor_photo_and_selects_nothing() {
    let (mut h, ids) = gallery(5);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Enter);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[1]), vec![]));
    press(&mut h, Key::Num5);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Num4);
    assert_eq!([1, 2, 3].map(|i| rating(&h, ids[i])), [5, 4, 0]);
    click(&mut h, "Back");
    at(&h, ids[2], &[]);
}

#[test]
fn a_lone_selected_photo_follows_the_one_on_screen() {
    // Opened with a double-click, then stepped: a rating back in the gallery
    // must not land on the photo from before.
    let (mut h, ids) = gallery(5);
    h.state_mut().session.select_single(ids[1]);
    h.state_mut().session.enter_module(Module::Develop);
    settle(&mut h);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    click(&mut h, "Back");
    at(&h, ids[3], &ids[3..4]);
}

#[test]
fn leaving_a_photo_by_mouse_or_keyboard_gives_the_same_state() {
    let leave: [fn(&mut App); 3] = [
        |h| click(h, "Back"),
        |h| {
            focus(h, Role::Button, "Back");
            press(h, Key::Enter);
        },
        |h| {
            focus(h, Role::Button, "Back");
            press(h, Key::Space);
        },
    ];
    for (i, leave) in leave.into_iter().enumerate() {
        let (mut h, ids) = gallery(8);
        press(&mut h, Key::ArrowRight);
        press(&mut h, Key::Enter);
        press(&mut h, Key::ArrowRight);
        press(&mut h, Key::ArrowRight);
        leave(&mut h);
        assert_eq!(h.state().session.module(), Module::Library, "way {i}");
        at(&h, ids[2], &[]);
        press(&mut h, Key::Space);
        at(&h, ids[2], &ids[2..3]);
        assert_eq!(h.state().session.module(), Module::Library);
        press(&mut h, Key::ArrowRight);
        at(&h, ids[3], &ids[2..3]);
    }
}

#[test]
fn clicks_set_the_cursor_and_the_anchor() {
    let (mut h, ids) = gallery(8);
    let pos: Vec<_> = ids.iter().map(|&id| tile(&h, id)).collect();
    click_with(&mut h, pos[2], Modifiers::NONE);
    at(&h, ids[2], &ids[2..3]);
    click_with(&mut h, pos[4], SHIFT);
    at(&h, ids[4], &ids[2..5]);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[5], &ids[2..6]);
    click_with(&mut h, pos[0], CTRL);
    at(&h, ids[0], &[ids[0], ids[2], ids[3], ids[4], ids[5]]);
    click_with(&mut h, pos[0], CTRL);
    at(&h, ids[0], &ids[2..6]);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[1], &ids[..2]);
    // Shift+click starts from wherever the arrows left the cursor.
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    click_with(&mut h, pos[5], SHIFT);
    at(&h, ids[5], &ids[3..6]);
    // A plain click leaves just that photo.
    click_with(&mut h, pos[4], Modifiers::NONE);
    at(&h, ids[4], &ids[4..5]);
}

#[test]
fn ctrl_shift_clicks_add_and_remove_runs() {
    let (mut h, ids) = gallery(8);
    let pos: Vec<_> = ids.iter().map(|&id| tile(&h, id)).collect();
    click_with(&mut h, pos[0], Modifiers::NONE);
    click_with(&mut h, pos[3], CTRL);
    click_with(&mut h, pos[5], CTRL | SHIFT);
    at(&h, ids[5], &[ids[0], ids[3], ids[4], ids[5]]);
    click_with(&mut h, pos[4], CTRL);
    click_with(&mut h, pos[3], CTRL | SHIFT);
    at(&h, ids[3], &[ids[0], ids[5]]);
    // From a cursor moved by the arrows, which is not selected: add.
    press(&mut h, Key::ArrowLeft);
    click_with(&mut h, pos[1], CTRL | SHIFT);
    at(&h, ids[1], &[ids[0], ids[5], ids[1], ids[2]]);
}

/// Press on one photo, cross the others in order and let go on the last.
fn drag(h: &mut App, through: &[egui::Pos2], held: Modifiers) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: held,
    };
    h.input_mut().modifiers = held;
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(through[0]));
    h.step();
    h.input_mut().events.push(button(through[0], true));
    h.step();
    for &pos in &through[1..] {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
    }
    let last = through[through.len() - 1];
    h.input_mut().events.push(button(last, false));
    h.step();
    h.input_mut().modifiers = Modifiers::NONE;
    settle(h);
}

#[test]
fn drags_follow_the_same_modifiers_and_the_keys_continue_them() {
    let (mut h, ids) = gallery(8);
    let pos: Vec<_> = ids.iter().map(|&id| tile(&h, id)).collect();
    drag(&mut h, &[pos[1], pos[2], pos[3]], Modifiers::NONE);
    at(&h, ids[3], &ids[1..4]);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[4], &ids[1..5]);
    press_with(&mut h, Key::ArrowLeft, SHIFT);

    for held in [CTRL, CTRL | SHIFT] {
        // Add a run, going too far and coming back.
        drag(&mut h, &[pos[5], pos[6], pos[7], pos[6]], held);
        at(&h, ids[6], &[ids[1], ids[2], ids[3], ids[5], ids[6]]);
        press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
        at(
            &h,
            ids[7],
            &[ids[1], ids[2], ids[3], ids[5], ids[6], ids[7]],
        );
        // Starting on a selected photo removes a run.
        drag(&mut h, &[pos[7], pos[6], pos[5]], held);
        at(&h, ids[5], &ids[1..4]);
    }
    // Shift alone runs from the cursor and replaces.
    press(&mut h, Key::ArrowLeft);
    drag(&mut h, &[pos[5], pos[6]], SHIFT);
    at(&h, ids[6], &ids[4..7]);
    // Pressing on a photo that is already selected makes no difference.
    drag(&mut h, &[pos[5], pos[6], pos[7]], SHIFT);
    at(&h, ids[7], &ids[4..8]);
}

#[test]
fn filters_hide_selected_photos_and_move_the_cursor_to_a_survivor() {
    let (mut h, ids) = gallery(8);
    for &i in &[0, 1, 5, 6] {
        h.state_mut().set_flag(ids[i], Flag::Pick);
    }
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    assert_eq!(
        (cursor(&h), selection(&h)),
        (Some(ids[3]), ids[1..4].to_vec())
    );
    h.state_mut().set_cull_filter(CullFilter {
        flag: Some(Flag::Pick),
        ..Default::default()
    });
    settle(&mut h);
    // ids[2] to ids[4] are hidden; the nearest survivor after ids[3] is ids[5],
    // although ids[1] is still selected.
    assert_eq!(cursor(&h), Some(ids[5]));
    assert_eq!(selection(&h), ids[1..2]);
    press(&mut h, Key::Num3);
    assert_eq!((rating(&h, ids[1]), rating(&h, ids[3])), (3, 0));
    assert_eq!(rating(&h, ids[5]), 0, "the cursor photo is not selected");

    h.state_mut().set_cull_filter(CullFilter::default());
    h.state_mut().set_sort(SortKey::Filename, SortOrder::Desc);
    settle(&mut h);
    assert_eq!((cursor(&h), selection(&h)), (Some(ids[5]), vec![ids[1]]));
}

#[test]
fn rating_a_photo_out_of_the_filter_moves_the_cursor_and_deselects_it() {
    let (mut h, ids) = gallery(5);
    h.state_mut().set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Unrated),
        ..Default::default()
    });
    settle(&mut h);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Num4);
    at(&h, ids[2], &[]);
    press(&mut h, Key::Num5);
    assert_eq!((rating(&h, ids[1]), rating(&h, ids[2])), (4, 5));
    at(&h, ids[3], &[]);
}

#[test]
fn removing_the_cursor_photo_takes_the_nearest_survivor() {
    for select in [true, false] {
        let (mut h, ids) = gallery(6);
        press(&mut h, Key::End);
        press(&mut h, Key::ArrowLeft);
        press(&mut h, Key::ArrowLeft);
        if select {
            press(&mut h, Key::Space);
        }
        let app = h.state_mut();
        app.session.catalog.remove_asset(ids[3]).unwrap();
        app.reload_assets();
        app.fixup_selection_after_delete();
        settle(&mut h);
        assert_eq!((cursor(&h), selection(&h)), (Some(ids[4]), vec![]));
        press(&mut h, Key::ArrowLeft);
        at(&h, ids[2], &[]);
    }
}

#[test]
fn ten_thousand_photos_only_load_what_is_on_screen() {
    let (mut h, ids) = gallery(10_000);
    press(&mut h, Key::End);
    h.run_steps(30);
    at(&h, ids[9_999], &[]);
    press(&mut h, Key::PageUp);
    h.run_steps(30);
    assert!(focused_on(&h, cursor(&h).unwrap()));
    press(&mut h, Key::Home);
    h.run_steps(30);
    at(&h, ids[0], &[]);
    press_with(&mut h, Key::End, CTRL | SHIFT);
    h.run_steps(30);
    at(&h, ids[9_999], &ids);
    press_with(&mut h, Key::ArrowLeft, CTRL | SHIFT);
    at(&h, ids[9_998], &ids[..9_999]);
    assert!(h.state().thumbs.requested_keys() < 900);
}

/// A photo open with the Photos lens pinned.
fn photos_lens(n: usize) -> (App, Vec<AssetId>) {
    let (mut h, ids) = gallery(n);
    crate::v2::lenses::restore(
        &h.ctx,
        crate::v2::lenses::Options {
            auto_pin: true,
            ..Default::default()
        },
    );
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Enter);
    click(&mut h, "Photos");
    assert!(h.state().review.grid.strip_shown(&h.ctx));
    (h, ids)
}

fn shown(h: &App) -> Option<AssetId> {
    h.state().session.active_id()
}

#[test]
fn photos_lens_moves_and_selects_like_the_gallery() {
    let (mut h, ids) = photos_lens(8);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::ArrowDown);
    at(&h, ids[2], &[]);
    assert_eq!(shown(&h), Some(ids[0]), "moving keeps the photo open");
    let open = h.query_all_by_label_contains(", open");
    let open: Vec<_> = open.filter_map(|n| n.accesskit_node().label()).collect();
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].starts_with(&file(&h, ids[0])), "{open:?}");
    press_with(&mut h, Key::ArrowDown, SHIFT);
    at(&h, ids[3], &ids[2..4]);
    assert_eq!(shown(&h), Some(ids[0]), "selecting keeps the photo open");
    press(&mut h, Key::Num4);
    let rated = |h: &App| ids.iter().map(|&id| rating(h, id)).collect::<Vec<_>>();
    assert_eq!(rated(&h), [4, 0, 0, 0, 0, 0, 0, 0]);
    // Open one of them, and a rating is for them all.
    press(&mut h, Key::Enter);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[3]), ids[2..4].into()));
    press(&mut h, Key::Num5);
    assert_eq!(rated(&h), [4, 0, 5, 5, 0, 0, 0, 0]);

    press(&mut h, Key::ArrowDown);
    press_with(&mut h, Key::ArrowDown, CTRL);
    press(&mut h, Key::Space);
    at(&h, ids[5], &[ids[2], ids[3], ids[5]]);
    press_with(&mut h, Key::ArrowDown, CTRL | SHIFT);
    at(&h, ids[6], &[ids[2], ids[3], ids[5], ids[6]]);
    press_with(&mut h, Key::ArrowUp, CTRL | SHIFT);
    press_with(&mut h, Key::Space, CTRL);
    at(&h, ids[5], &ids[2..4]);
    assert_eq!(shown(&h), Some(ids[3]));
    press(&mut h, Key::End);
    at(&h, ids[7], &ids[2..4]);
    press(&mut h, Key::Enter);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[7]), ids[2..4].into()));
    press(&mut h, Key::Home);
    at(&h, ids[0], &ids[2..4]);
    press_with(&mut h, Key::A, CTRL);
    assert_eq!((cursor(&h), selection(&h)), (Some(ids[0]), ids.clone()));
}

#[test]
fn ctrl_clicking_the_open_photo_away_keeps_it_open() {
    let (mut h, ids) = photos_lens(3);
    for picked in [true, false] {
        let at = tile(&h, ids[0]);
        click_with(&mut h, at, CTRL);
        assert_eq!(h.state().session.is_selected(ids[0]), picked);
        assert_eq!(shown(&h), Some(ids[0]));
        assert_eq!(h.state().session.module(), Module::Develop);
    }
}

#[test]
fn left_and_right_step_the_open_photo_wherever_the_cursor_is() {
    let (mut h, ids) = photos_lens(8);
    for _ in 0..5 {
        press(&mut h, Key::ArrowDown);
    }
    at(&h, ids[5], &[]);
    press(&mut h, Key::ArrowRight);
    at(&h, ids[1], &[]);
    assert_eq!(shown(&h), Some(ids[1]));
    press(&mut h, Key::ArrowLeft);
    press(&mut h, Key::ArrowLeft);
    assert_eq!((shown(&h), cursor(&h)), (Some(ids[0]), Some(ids[0])));
}

#[test]
fn photos_lens_escape_clears_the_selection_and_leaving_lands_on_the_photo() {
    let (mut h, ids) = photos_lens(6);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::Space);
    // One selected photo that is not the open one is still a selection.
    press(&mut h, Key::Escape);
    at(&h, ids[1], &[]);
    press_with(&mut h, Key::ArrowDown, SHIFT);
    press(&mut h, Key::Escape);
    at(&h, ids[2], &[]);
    assert_eq!(shown(&h), Some(ids[0]));
    press(&mut h, Key::Num5);
    assert_eq!((rating(&h, ids[0]), rating(&h, ids[2])), (5, 0));

    click(&mut h, "Back");
    at(&h, ids[0], &[]);
}

#[test]
fn a_collection_overview_never_deletes_the_hidden_cursor_photo() {
    let (mut h, _) = gallery(3);
    press(&mut h, Key::ArrowRight);
    h.state_mut().review.collections = true;
    settle(&mut h);
    assert!(h.state().cull_targets().is_empty());
    press(&mut h, Key::Delete);
    assert!(h.state().overlays.delete_prompt.is_none());
}

#[test]
fn left_and_right_in_an_open_photo_leave_space_to_zoom() {
    let (mut h, ids) = photos_lens(4);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Space);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[1]), vec![]));
}

#[test]
fn selection_fill_and_cursor_outline_stand_apart_in_both_themes() {
    fn luminance(c: egui::Color32) -> f32 {
        let linear = |v: u8| egui::ecolor::linear_f32_from_gamma_u8(v);
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    }
    fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
        let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
        a.max(b) / a.min(b)
    }
    // The workspace behind the tiles in the light and dark themes.
    for (light, table) in [(true, 225), (false, 33)] {
        let table = egui::Color32::from_gray(table);
        let (fill, ink) = (selected_fill(light), cursor_ink(light));
        assert!(contrast(fill, table) > 1.25, "selected, light: {light}");
        // The outline is see-through, so judge what shows over each.
        let over = |back: egui::Color32| back.blend(ink);
        assert!(contrast(over(table), table) >= 3., "cursor, light: {light}");
        assert!(contrast(over(fill), fill) >= 3., "both, light: {light}");
    }
}

#[test]
fn the_message_says_how_many_photos_a_key_marked() {
    let (mut h, ids) = gallery(4);
    let shown = |h: &App| {
        let now = std::time::Instant::now();
        let message = h.state().cull_toast.visible_at(now);
        message.map(|m| m.text.clone()).unwrap_or_default()
    };
    h.state_mut().session.select_single(ids[0]);
    settle(&mut h);
    press(&mut h, Key::Num3);
    assert_eq!(shown(&h), "3 stars");
    h.state_mut().session.select(ids[..3].to_vec());
    settle(&mut h);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().session.module(), Module::Develop);
    press(&mut h, Key::Num5);
    assert_eq!(shown(&h), "5 stars, 3 photos");
    assert_eq!([0, 1, 2, 3].map(|i| rating(&h, ids[i])), [5, 5, 5, 0]);
}

/// How many general focus rings the last frame drew.
fn rings(h: &App) -> usize {
    let blue = [
        egui::Color32::from_rgb(0, 90, 200),
        egui::Color32::from_rgb(130, 190, 255),
    ];
    let shapes = h.output().shapes.iter();
    let ring = |s: &&egui::epaint::ClippedShape| matches!(&s.shape, egui::Shape::Rect(r) if blue.contains(&r.stroke.color));
    shapes.filter(ring).count()
}

#[test]
fn a_tile_at_the_cursor_has_no_second_outline() {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        for in_front in [true, false] {
            let (mut h, ids) = gallery(6);
            h.ctx.set_theme(theme);
            h.input_mut().focused = in_front;
            press(&mut h, Key::ArrowRight);
            press(&mut h, Key::ArrowRight);
            assert!(focused_on(&h, ids[1]));
            assert_eq!(rings(&h), 0, "{theme:?}, in front: {in_front}");
        }
    }
    // Other controls have the ring.
    let (mut h, _) = gallery(6);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Tab);
    let mut tabs = 0;
    while rings(&h) == 0 && tabs < 20 {
        press(&mut h, Key::Tab);
        tabs += 1;
    }
    assert_eq!(rings(&h), 1);
}
