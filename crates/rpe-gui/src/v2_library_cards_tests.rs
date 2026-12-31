//! #628: the Collections overview follows the gallery's keys. These drive the
//! whole app with real keys and clicks.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use egui::{accesskit::Role, Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::{NodeT, Queryable};
use rpe_catalog::collections as db;

const CTRL: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;

/// Collections of the given sizes, taken from the photos in order, followed
/// by the card for photos without an import, which holds all of them.
fn overview(sizes: &[usize]) -> (App, Vec<Vec<AssetId>>) {
    let (mut app, _) = app_with_photos(sizes.iter().sum::<usize>().max(1));
    app.session.enter_module(Module::Library);
    app.session.select([]);
    app.session.set_cursor(None);
    let all = app.selection_order();
    let mut rest = &all[..];
    let mut members = Vec::new();
    for (i, &n) in sizes.iter().enumerate() {
        let (these, after) = rest.split_at(n);
        db::create(&app.session.catalog, &format!("Set {i}"), these).unwrap();
        members.push(these.to_vec());
        rest = after;
    }
    members.push(all);
    albums::refresh(&mut app);
    app.review.collections = true;
    (launch(app, true), members)
}

fn card(h: &App, i: usize) -> egui::Pos2 {
    let name = format!("Set {i} ");
    h.get_by(|n| n.role() == Role::ListBoxOption && n.label().is_some_and(|l| l.starts_with(&name)))
        .rect()
        .center()
}

/// The collection at the cursor, by its number in creation order.
fn at(h: &App) -> Option<i64> {
    match h.state().review.cards.picks.cursor() {
        Some(albums::Key::Album(id)) => Some(id - 1),
        Some(albums::Key::Import(_)) => Some(99),
        None => None,
    }
}

fn focused(h: &App) -> Option<String> {
    h.query_by(|n| n.is_focused())
        .and_then(|n| n.accesskit_node().label())
}

fn selection(h: &App) -> Vec<AssetId> {
    let mut ids = h.state().session.selection().to_vec();
    ids.sort_unstable();
    ids
}

fn sorted(groups: &[&Vec<AssetId>]) -> Vec<AssetId> {
    let mut ids: Vec<_> = groups.iter().flat_map(|g| g.iter().copied()).collect();
    ids.sort_unstable();
    ids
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
fn arrows_move_between_cards_and_keep_the_selection() {
    let (mut h, sets) = overview(&[2, 2, 2, 2]);
    press(&mut h, Key::ArrowRight);
    assert_eq!((at(&h), selection(&h)), (Some(0), vec![]));
    assert_eq!(focused(&h).as_deref(), Some("Set 0 2 photos"));
    press(&mut h, Key::Space);
    press(&mut h, Key::ArrowRight);
    press_with(&mut h, Key::ArrowRight, CTRL);
    assert_eq!((at(&h), selection(&h)), (Some(2), sorted(&[&sets[0]])));
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    assert_eq!(selection(&h), sorted(&[&sets[0], &sets[2], &sets[3]]));
    press_with(&mut h, Key::ArrowLeft, CTRL | SHIFT);
    assert_eq!(selection(&h), sorted(&[&sets[0], &sets[2]]));
    press(&mut h, Key::Escape);
    assert_eq!((at(&h), selection(&h)), (Some(2), vec![]));
    press_with(&mut h, Key::ArrowLeft, SHIFT);
    assert_eq!(selection(&h), sorted(&[&sets[1], &sets[2]]));
    press(&mut h, Key::Home);
    assert_eq!(at(&h), Some(0));
    press(&mut h, Key::End);
    assert_eq!(at(&h), Some(99));
    assert_eq!(selection(&h), sorted(&[&sets[1], &sets[2]]));
}

#[test]
fn enter_opens_the_clicked_collection_and_back_returns_to_its_card() {
    let (mut h, sets) = overview(&[2, 3, 1]);
    let pos = card(&h, 1);
    click_with(&mut h, pos, Modifiers::NONE);
    assert_eq!((at(&h), selection(&h)), (Some(1), sorted(&[&sets[1]])));
    press(&mut h, Key::Enter);
    let app = h.state();
    assert_eq!(app.visible_asset_ids().len(), 3);
    assert!(app.session.selection().is_empty());
    assert_eq!(app.session.cursor(), Some(sets[1][0]));
    // The keyboard is on that photo, so the gallery's keys go on from it.
    press(&mut h, Key::ArrowRight);
    assert_eq!(h.state().session.cursor(), Some(sets[1][1]));
    press_with(&mut h, Key::ArrowLeft, Modifiers::ALT);
    assert!(h.state().browse.library_filter().is_none());
    assert_eq!(at(&h), Some(1));
    assert_eq!(focused(&h).as_deref(), Some("Set 1 3 photos"));
    press(&mut h, Key::ArrowRight);
    assert_eq!(at(&h), Some(2));
}

#[test]
fn a_double_click_opens_a_collection_with_nothing_selected() {
    let (mut h, _) = overview(&[2, 3]);
    let pos = card(&h, 1);
    crate::smoke_helpers::primary_clicks(&mut h, pos, 2);
    settle(&mut h);
    assert_eq!(h.state().visible_asset_ids().len(), 3);
    assert!(h.state().session.selection().is_empty());
}

#[test]
fn an_empty_collection_can_be_reached_and_opened() {
    let (mut h, sets) = overview(&[1, 0, 1]);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::ArrowRight);
    assert_eq!(focused(&h).as_deref(), Some("Set 1 No photos"));
    press(&mut h, Key::Space);
    assert!(selection(&h).is_empty());
    press_with(&mut h, Key::ArrowRight, CTRL | SHIFT);
    assert_eq!(selection(&h), sorted(&[&sets[2]]));
    press(&mut h, Key::ArrowLeft);
    press(&mut h, Key::Enter);
    assert!(h.state().browse.library_filter().is_some());
    assert!(h.state().visible_asset_ids().is_empty());
}

#[test]
fn clicks_and_drags_follow_the_same_modifiers() {
    let (mut h, sets) = overview(&[1, 1, 1, 1, 1]);
    let pos: Vec<_> = (0..5).map(|i| card(&h, i)).collect();
    click_with(&mut h, pos[0], Modifiers::NONE);
    click_with(&mut h, pos[2], CTRL);
    assert_eq!(selection(&h), sorted(&[&sets[0], &sets[2]]));
    click_with(&mut h, pos[4], CTRL | SHIFT);
    let run = sorted(&[&sets[0], &sets[2], &sets[3], &sets[4]]);
    assert_eq!(selection(&h), run);
    click_with(&mut h, pos[1], SHIFT);
    assert_eq!(selection(&h), sorted(&[&sets[1], &sets[2]]));
    drag(&mut h, &[pos[3], pos[4], pos[4]]);
    assert_eq!(selection(&h), sorted(&[&sets[3], &sets[4]]));
    assert_eq!(at(&h), Some(4));
    // Dragging from a selected card takes the ones passed out of it.
    h.run_steps(40);
    drag(&mut h, &[pos[4], pos[3], pos[3]]);
    assert!(selection(&h).is_empty());
}

#[test]
fn cards_that_share_a_cover_are_selected_one_by_one() {
    // The last card holds every photo, so its cover is also the first set's.
    let (mut h, sets) = overview(&[1, 1]);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Space);
    assert_eq!(selection(&h), sorted(&[&sets[0]]));
    let selected =
        h.get_all_by(|n| n.role() == Role::ListBoxOption && n.is_selected() == Some(true));
    assert_eq!(selected.count(), 1);
    press(&mut h, Key::End);
    press(&mut h, Key::Space);
    assert_eq!(selection(&h), sorted(&[&sets[2]]));
}

#[test]
fn far_cards_scroll_into_view_and_a_hidden_card_hands_over_its_place() {
    let (mut h, _) = overview(&[1; 60]);
    let cols = h.state().review.cards.cols as i64;
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::ArrowDown);
    assert_eq!(at(&h), Some(cols));
    press(&mut h, Key::End);
    press(&mut h, Key::ArrowLeft);
    assert_eq!(focused(&h).as_deref(), Some("Set 59 1 photos"));
    // The filter hides every photo, and with them the card at the end.
    press(&mut h, Key::ArrowRight);
    let picked = CullFilter {
        flag: Some(Flag::Pick),
        ..Default::default()
    };
    h.state_mut().set_cull_filter(picked);
    settle(&mut h);
    assert_eq!(at(&h), Some(59));
    assert_eq!(focused(&h).as_deref(), Some("Set 59 No photos"));
}

#[test]
fn keys_leave_the_cards_alone_while_a_dialog_or_field_has_them() {
    let (mut h, _) = overview(&[1, 1]);
    press(&mut h, Key::ArrowRight);
    h.state_mut().review.add = Some(albums::Dialog::Name(None, String::new(), vec![]));
    settle(&mut h);
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Enter);
    assert_eq!(at(&h), Some(0));
    assert!(h.state().browse.library_filter().is_none());
}

#[test]
fn collections_with_a_shared_cover_hover_independently() {
    let (mut app, ids) = app_with_photos(1);
    app.session.enter_module(Module::Library);
    app.session.select([]);
    app.session.set_cursor(None);
    db::create(&app.session.catalog, "Set 0", &ids).unwrap();
    db::create(&app.session.catalog, "Set 1", &ids).unwrap();
    albums::refresh(&mut app);
    app.review.collections = true;
    let mut h = launch_at(app, true, 0.04);
    let first = card(&h, 0);
    let second = card(&h, 1);
    assert_eq!(first.y, second.y, "cards should share a row");

    h.hover_at(first);
    settle(&mut h);
    let hovered = |center| {
        h.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Rect(rect)
                if rect.rect.center().distance(center) < 1.
                    && (1..=14).contains(&rect.fill.a())
                    && rect.corner_radius == 9.into())
        })
    };
    assert!(
        hovered(first),
        "the card under the pointer should highlight"
    );
    assert!(!hovered(second), "the other card should not highlight");
}

#[test]
fn gallery_header_counts_matching_and_selected_photos_within_the_collection() {
    let (mut app, ids) = app_with_photos(4);
    app.session.enter_module(Module::Library);
    app.session.select([]);
    let collection = db::create(&app.session.catalog, "Weekend", &ids[..3]).unwrap();
    app.asset_mut(ids[0]).unwrap().cull.flag = Flag::Pick;
    app.asset_mut(ids[3]).unwrap().cull.flag = Flag::Pick;
    app.set_library_filter(Some(LibraryFilter::Album {
        collection: Some(collection),
        name: "Weekend".into(),
        ids: ids[..3].iter().copied().collect(),
    }));
    let mut h = launch(app, true);
    h.get_by_label("3 photos");

    h.state_mut().set_cull_filter(CullFilter {
        flag: Some(Flag::Pick),
        ..Default::default()
    });
    // Even a retained selection from another scope or hidden by the cull
    // filter should not appear in this view's count.
    h.state_mut().session.select([ids[0], ids[1], ids[3]]);
    settle(&mut h);
    h.get_by_label("1 of 3 photos · 1 selected");

    h.state_mut().set_cull_filter(CullFilter {
        flag: Some(Flag::Reject),
        ..Default::default()
    });
    settle(&mut h);
    h.get_by_label("0 of 3 photos");
}
