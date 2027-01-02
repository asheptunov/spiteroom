#![allow(dead_code)]
#[path = "../src/gallery_compare.rs"]
mod compare;
#[path = "../src/library_cull.rs"]
mod cull;
#[path = "../src/keyboard.rs"]
mod keyboard;
#[path = "../src/gallery_review.rs"]
mod review;
#[path = "../src/gallery_selection.rs"]
mod selection;

use rpe_catalog::{Catalog, Filter, Flag, NewAsset, QuerySpec};

fn asset(catalog: &Catalog, index: u32) -> rpe_catalog::AssetId {
    catalog
        .insert_asset(&NewAsset {
            path: format!("photo-{index}.dng").into(),
            filename: format!("photo-{index}.dng"),
            content_hash: format!("{index:064x}"),
            file_size: 1000,
            captured_at: None,
            metadata: serde_json::from_value(serde_json::json!({
                "make":"Test","model":"Camera","orientation":"Normal","width":16,"height":16,
                "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
                "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
            }))
            .unwrap(),
            develop: Default::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap()
}

#[test]
fn review_freezes_filtered_order_and_undo_restores_photo_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("Library.rpedb")).unwrap();
    let ids: Vec<_> = (0..3).map(|index| asset(&catalog, index)).collect();
    for &id in &ids {
        catalog.set_rating(id, 4).unwrap();
    }
    let spec = QuerySpec {
        filter: Filter {
            min_rating: Some(4),
            ..Default::default()
        },
        sort: None,
        page: None,
    };
    let ids = catalog
        .query_photo_summaries(&spec)
        .unwrap()
        .into_iter()
        .map(|photo| photo.id)
        .collect::<Vec<_>>();
    let mut review = review::Review::new(ids.clone()).unwrap();
    review.advance = true;
    review.mark(&catalog, cull::Cull::Rating(1)).unwrap();
    assert_eq!(catalog.query_photo_summaries(&spec).unwrap().len(), 2);
    assert_eq!(review.current(), ids[1]);
    review
        .mark(&catalog, cull::Cull::Flag(Flag::Reject))
        .unwrap();
    assert_eq!(review.current(), ids[2]);
    review.step(true);
    assert_eq!(review.current(), ids[2]);
    review.undo(&catalog).unwrap();
    assert_eq!(review.current(), ids[1]);
    assert_eq!(
        catalog.get(ids[1]).unwrap().unwrap().cull.flag,
        Flag::Unflagged
    );
    review.undo(&catalog).unwrap();
    assert_eq!(review.current(), ids[0]);
    assert_eq!(catalog.query_photo_summaries(&spec).unwrap().len(), 3);
    assert!(!review.can_undo());
    review.advance = false;
    review.mark(&catalog, cull::Cull::Rating(2)).unwrap();
    assert_eq!(review.current(), ids[0]);
    review.step(true);
    catalog.remove_asset(ids[1]).unwrap();
    assert!(review.mark(&catalog, cull::Cull::Rating(5)).is_err());
    assert_eq!(review.current(), ids[1]);
}

fn key_event(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

#[test]
fn review_keyboard_respects_focused_navigation_and_allows_marks() {
    use egui::{Context, Id, Key, Modifiers, RawInput};
    let directory = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(directory.path().join("Library.rpedb")).unwrap();
    let mut review = review::Review::new(vec![asset(&catalog, 0)]).unwrap();
    let ctx = Context::default();
    let canvas = Id::new("review-canvas");
    review.canvas(canvas);
    let map = keyboard::Bindings::default();
    let mut command = |key, modifiers, focused| {
        ctx.memory_mut(|memory| memory.request_focus(focused));
        let mut raw = RawInput {
            events: vec![
                key_event(key, true, modifiers),
                key_event(key, false, modifiers),
            ],
            ..Default::default()
        };
        review.raw_input(&ctx, &mut raw, &map);
        review.take_keyboard()
    };
    let button = Id::new("review-control");
    assert_eq!(command(Key::ArrowRight, Modifiers::NONE, button), None);
    assert_eq!(
        command(Key::ArrowRight, Modifiers::NONE, canvas),
        Some(review::Action::Step(true))
    );
    assert_eq!(
        command(Key::Num4, Modifiers::NONE, button),
        Some(review::Action::Mark(cull::Cull::Rating(4)))
    );
    assert_eq!(
        command(Key::Num6, Modifiers::NONE, button),
        Some(review::Action::Mark(cull::Cull::Label(
            rpe_catalog::ColorLabel::Red
        )))
    );
}

#[test]
fn raw_review_repeat_cannot_mark_the_next_photo_before_release() {
    use egui::{Context, Event, Key, Modifiers, RawInput};
    let directory = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(directory.path().join("Library.rpedb")).unwrap();
    let ids: Vec<_> = (0..3).map(|index| asset(&catalog, index)).collect();
    let mut review = review::Review::new(ids.clone()).unwrap();
    review.advance = true;
    let map = keyboard::Bindings::default();
    let ctx = Context::default();
    let press = || {
        vec![
            key_event(Key::P, true, Modifiers::NONE),
            Event::Text("p".into()),
        ]
    };
    let mut route = |events| {
        let mut raw = RawInput {
            events,
            ..Default::default()
        };
        review.raw_input(&ctx, &mut raw, &map);
        if let Some(action) = review.take_keyboard() {
            review.apply(&catalog, action).unwrap();
        }
        review.current()
    };
    // egui-winit delivers repeat=false before egui sees the repeated key.
    assert_eq!(route(press()), ids[1]);
    assert_eq!(route(press()), ids[1]);
    assert_eq!(
        catalog.get(ids[1]).unwrap().unwrap().cull.flag,
        Flag::Unflagged
    );
    assert_eq!(
        route(vec![key_event(Key::P, false, Modifiers::NONE)]),
        ids[1]
    );
    assert_eq!(route(press()), ids[2]);
    assert_eq!(catalog.get(ids[1]).unwrap().unwrap().cull.flag, Flag::Pick);
}

#[test]
fn review_raw_commands_wait_for_persistent_popup_to_close() {
    use egui::{Context, Id, Key, Modifiers, Popup, RawInput};
    let directory = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(directory.path().join("Library.rpedb")).unwrap();
    let ids: Vec<_> = (0..2).map(|index| asset(&catalog, index)).collect();
    let mut review = review::Review::new(ids.clone()).unwrap();
    let ctx = Context::default();
    let popup = Id::new("review-rating-menu");
    let map = keyboard::Bindings::default();
    // Opening directly models the first raw hook following a menu interaction.
    Popup::open_id(&ctx, popup);
    assert!(!ctx.any_popup_open());
    assert!(Popup::is_any_open(&ctx));
    for (key, modifiers) in [
        (Key::Num4, Modifiers::NONE),
        (Key::P, Modifiers::NONE),
        (Key::Z, Modifiers::COMMAND),
        (Key::ArrowRight, Modifiers::NONE),
    ] {
        let events = vec![
            key_event(key, true, modifiers),
            key_event(key, false, modifiers),
        ];
        let mut raw = RawInput {
            events: events.clone(),
            ..Default::default()
        };
        review.raw_input(&ctx, &mut raw, &map);
        assert_eq!(review.take_keyboard(), None);
        assert_eq!(raw.events, events);
    }
    assert_eq!(review.current(), ids[0]);
    assert_eq!(
        catalog.get(ids[0]).unwrap().unwrap().cull.flag,
        Flag::Unflagged
    );
    Popup::close_id(&ctx, popup);
    let mut raw = RawInput {
        events: vec![key_event(Key::P, true, Modifiers::NONE)],
        ..Default::default()
    };
    review.raw_input(&ctx, &mut raw, &map);
    assert_eq!(
        review.take_keyboard(),
        Some(review::Action::Mark(cull::Cull::Flag(Flag::Pick)))
    );
}
