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

#[test]
fn review_keyboard_does_not_repeat_cull_decisions_or_steal_focused_navigation() {
    use eframe::egui::{self, Event, Key, Modifiers};
    let ctx = egui::Context::default();
    let command = |key, repeat, modifiers, navigation_allowed| {
        let mut action = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat,
                    modifiers,
                }],
                ..Default::default()
            },
            |ui| {
                action = ui.input(|input| {
                    review::keyboard(input, navigation_allowed, &keyboard::Bindings::default())
                })
            },
        );
        // Release between key presses to reset egui's key-repeat detection.
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: false,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |_| {},
        );
        action
    };
    assert_eq!(
        command(Key::ArrowRight, false, Modifiers::NONE, false),
        None
    );
    assert_eq!(
        command(Key::ArrowRight, false, Modifiers::NONE, true),
        Some(review::Action::Step(true))
    );
    assert_eq!(
        command(Key::Num4, false, Modifiers::NONE, false),
        Some(review::Action::Mark(cull::Cull::Rating(4)))
    );
    assert_eq!(
        command(Key::Num6, false, Modifiers::NONE, false),
        Some(review::Action::Mark(cull::Cull::Label(
            rpe_catalog::ColorLabel::Red
        )))
    );
    let mut first = None;
    let mut repeat = None;
    for result in [&mut first, &mut repeat] {
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![Event::Key {
                    key: Key::X,
                    physical_key: Some(Key::X),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                *result =
                    ui.input(|input| review::keyboard(input, true, &keyboard::Bindings::default()))
            },
        );
    }
    assert_eq!(
        first,
        Some(review::Action::Mark(cull::Cull::Flag(Flag::Reject)))
    );
    assert_eq!(repeat, None);
}
