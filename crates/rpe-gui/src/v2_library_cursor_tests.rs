//! #602: the keyboard position and the selection are separate, in the Gallery
//! and in the Photos lens. These drive the whole app with real keys.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use egui::{accesskit::Role, Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::Queryable;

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
    assert_eq!((cursor(h), selection(h)), (Some(id), selected.to_vec()));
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
fn arrows_select_one_shift_extends_and_ctrl_moves_only_the_cursor() {
    let (mut h, ids) = gallery(30);
    let cols = columns(&h);
    assert!((2..15).contains(&cols), "{cols} columns");
    press(&mut h, Key::ArrowRight);
    at(&h, ids[0], &ids[..1]);
    press(&mut h, Key::ArrowRight);
    at(&h, ids[1], &ids[1..2]);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[3], &ids[1..4]);
    press_with(&mut h, Key::ArrowLeft, SHIFT);
    at(&h, ids[2], &ids[1..3]);

    press_with(&mut h, Key::ArrowRight, CTRL);
    press_with(&mut h, Key::ArrowRight, CTRL);
    press_with(&mut h, Key::ArrowRight, CTRL);
    at(&h, ids[5], &ids[1..3]);
    press(&mut h, Key::Space);
    at(&h, ids[5], &[ids[1], ids[2], ids[5]]);
    press_with(&mut h, Key::ArrowRight, CTRL);
    press_with(&mut h, Key::ArrowRight, CTRL);
    press_with(&mut h, Key::Space, CTRL);
    at(&h, ids[7], &[ids[1], ids[2], ids[5], ids[7]]);
    press_with(&mut h, Key::Space, CTRL);
    at(&h, ids[7], &[ids[1], ids[2], ids[5]]);
    // The toggled photo is the anchor, and Ctrl+Shift keeps the rest.
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    at(&h, ids[8], &[ids[1], ids[2], ids[5], ids[7], ids[8]]);
    press(&mut h, Key::ArrowRight);
    at(&h, ids[9], &ids[9..10]);
}

#[test]
fn home_end_and_page_keys_follow_the_same_modifiers() {
    let (mut h, ids) = gallery(200);
    let cols = columns(&h);
    press(&mut h, Key::End);
    at(&h, ids[199], &ids[199..]);
    press(&mut h, Key::Home);
    at(&h, ids[0], &ids[..1]);
    press(&mut h, Key::PageDown);
    let page = h.state().review.grid.page;
    assert!(page > 1);
    at(&h, ids[page * cols], &ids[page * cols..page * cols + 1]);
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
    at(&h, short[n - 1], &short[n - 1..]);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::ArrowRight);
    at(&h, short[n - 1], &short[n - 1..]);

    let (mut one, ids) = gallery(1);
    for key in [Key::ArrowDown, Key::End, Key::PageDown, Key::ArrowLeft] {
        press(&mut one, key);
        at(&one, ids[0], &ids);
    }
    press(&mut one, Key::Escape);
    press(&mut one, Key::ArrowUp);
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
    press(&mut h, Key::Escape);
    at(&h, ids[2], &[]);
    press(&mut h, Key::ArrowRight);
    at(&h, ids[3], &ids[3..4]);
    press(&mut h, Key::Space);
    at(&h, ids[3], &[]);
    press(&mut h, Key::Space);
    at(&h, ids[3], &ids[3..4]);
    press_with(&mut h, Key::A, CTRL);
    at(&h, ids[3], &ids);
    assert_eq!(h.state().session.active_id(), Some(ids[3]));
}

#[test]
fn tab_focus_and_the_cursor_are_one_position() {
    let (mut h, ids) = gallery(6);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Tab);
    at(&h, ids[1], &ids[..1]);
    press(&mut h, Key::Space);
    at(&h, ids[1], &ids[..2]);
    press(&mut h, Key::ArrowRight);
    at(&h, ids[2], &ids[2..3]);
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
    // Outside the selection, Enter opens that photo alone.
    press_with(&mut h, Key::ArrowRight, CTRL);
    press_with(&mut h, Key::ArrowRight, CTRL);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().session.active_id(), Some(ids[4]));
    assert_eq!(selection(&h), ids[4..5]);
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
        at(&h, ids[2], &ids[2..3]);
        press(&mut h, Key::Space);
        at(&h, ids[2], &[]);
        assert_eq!(h.state().session.module(), Module::Library);
        press(&mut h, Key::ArrowRight);
        at(&h, ids[3], &ids[3..4]);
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
        if !select {
            press(&mut h, Key::Escape);
        }
        let app = h.state_mut();
        app.session.catalog.remove_asset(ids[3]).unwrap();
        app.reload_assets();
        app.fixup_selection_after_delete();
        settle(&mut h);
        assert_eq!((cursor(&h), selection(&h)), (Some(ids[4]), vec![]));
        press(&mut h, Key::ArrowLeft);
        at(&h, ids[2], &ids[2..3]);
    }
}

#[test]
fn ten_thousand_photos_only_load_what_is_on_screen() {
    let (mut h, ids) = gallery(10_000);
    press(&mut h, Key::End);
    h.run_steps(30);
    at(&h, ids[9_999], &ids[9_999..]);
    press(&mut h, Key::PageUp);
    h.run_steps(30);
    assert!(focused_on(&h, cursor(&h).unwrap()));
    press(&mut h, Key::Home);
    h.run_steps(30);
    at(&h, ids[0], &ids[..1]);
    assert!(h.state().thumbs.requested_keys() < 600);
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
fn photos_lens_extends_moves_and_toggles_like_the_gallery() {
    let (mut h, ids) = photos_lens(8);
    press(&mut h, Key::ArrowRight);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[1]), vec![ids[1]]));
    press_with(&mut h, Key::ArrowDown, SHIFT);
    press_with(&mut h, Key::ArrowRight, SHIFT);
    at(&h, ids[3], &ids[1..4]);
    assert_eq!(shown(&h), Some(ids[3]));
    press(&mut h, Key::Num4);
    for (i, &id) in ids.iter().enumerate() {
        assert_eq!(rating(&h, id), if (1..4).contains(&i) { 4 } else { 0 });
    }

    press_with(&mut h, Key::ArrowDown, CTRL);
    press_with(&mut h, Key::ArrowDown, CTRL);
    at(&h, ids[5], &ids[1..4]);
    assert_eq!(shown(&h), Some(ids[3]), "Ctrl moves the cursor only");
    press(&mut h, Key::Space);
    at(&h, ids[5], &[ids[1], ids[2], ids[3], ids[5]]);
    assert_eq!(shown(&h), Some(ids[3]), "toggling keeps the photo open");
    press_with(&mut h, Key::Space, CTRL);
    at(&h, ids[5], &ids[1..4]);
    press(&mut h, Key::Enter);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[5]), vec![ids[5]]));

    press(&mut h, Key::End);
    at(&h, ids[7], &ids[7..]);
    press(&mut h, Key::Home);
    at(&h, ids[0], &ids[..1]);
    press_with(&mut h, Key::A, CTRL);
    assert_eq!((cursor(&h), selection(&h)), (Some(ids[0]), ids.clone()));
}

#[test]
fn photos_lens_escape_clears_the_selection_and_leaving_lands_on_the_photo() {
    let (mut h, ids) = photos_lens(6);
    press_with(&mut h, Key::ArrowDown, SHIFT);
    press_with(&mut h, Key::ArrowDown, SHIFT);
    press(&mut h, Key::Escape);
    assert_eq!((cursor(&h), selection(&h)), (Some(ids[2]), vec![]));
    assert_eq!(shown(&h), Some(ids[2]));
    press_with(&mut h, Key::ArrowDown, CTRL);
    press(&mut h, Key::Num5);
    assert_eq!(rating(&h, ids[3]), 5, "nothing selected: the cursor photo");
    assert_eq!(rating(&h, ids[2]), 0);

    click(&mut h, "Back");
    at(&h, ids[2], &[]);
}

#[test]
fn left_and_right_in_an_open_photo_leave_space_to_zoom() {
    let (mut h, ids) = photos_lens(4);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Space);
    assert_eq!((shown(&h), selection(&h)), (Some(ids[1]), vec![ids[1]]));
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
        assert!(contrast(ink, table) >= 3., "cursor, light: {light}");
        assert!(contrast(ink, fill) >= 3., "both, light: {light}");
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
