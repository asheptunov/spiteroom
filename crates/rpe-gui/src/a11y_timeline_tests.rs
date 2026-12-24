//! #600: every rating, flag and label change can be undone, and the editor
//! takes edits and those changes in the order they were made. Both interfaces.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_with_photos, fake_asset_n};
use egui::{Key, Modifiers};
use rpe_catalog::batch;

fn editor(preview: bool) -> (App, Vec<AssetId>) {
    let (app, ids) = app_with_photos(2);
    (launch(app, preview), ids)
}

fn cull(h: &App, id: AssetId) -> (u8, Flag, ColorLabel) {
    let cull = h.state().session.catalog.get(id).unwrap().unwrap().cull;
    (cull.rating, cull.flag, cull.label)
}

fn edits(h: &App) -> (f32, f32) {
    let working = h.state().develop.working();
    (working.exposure, working.contrast)
}

const NONE: (u8, Flag, ColorLabel) = (0, Flag::Unflagged, ColorLabel::None);

#[test]
fn one_photos_rating_flag_and_label_undo_and_redo_in_both_workspaces() {
    for preview in UIS {
        for module in [Module::Develop, Module::Library] {
            let (mut app, ids) = app_with_photos(2);
            app.session.enter_module(module);
            let mut h = launch(app, preview);
            h.state_mut().rate_selection(3);
            h.state_mut().flag_selection(Flag::Pick);
            h.state_mut().label_selection(ColorLabel::Red);
            settle(&mut h);
            let all = (3, Flag::Pick, ColorLabel::Red);
            let at = format!("{} {module:?}", name(preview));
            undo(&mut h);
            assert_eq!(cull(&h, ids[0]), (3, Flag::Pick, ColorLabel::None), "{at}");
            undo(&mut h);
            undo(&mut h);
            assert_eq!(cull(&h, ids[0]), NONE, "{at}");
            for _ in 0..3 {
                redo(&mut h);
            }
            assert_eq!(cull(&h, ids[0]), all, "{at}");
            assert_eq!(h.state().session.module(), module, "{at}");
        }
    }
}

/// The controls each editor shows: Classic UI's side panel, New UI's Rate lens.
#[test]
fn a_rating_control_in_the_editor_can_be_undone() {
    for preview in UIS {
        let (mut h, ids) = editor(preview);
        if preview {
            click(&mut h, "Rate");
            click(&mut h, "Pick");
        } else {
            click(&mut h, "Pick");
        }
        assert_eq!(cull(&h, ids[0]).1, Flag::Pick, "{}", name(preview));
        undo(&mut h);
        assert_eq!(cull(&h, ids[0]).1, Flag::Unflagged, "{}", name(preview));
    }
}

#[test]
fn edits_and_ratings_undo_and_redo_in_the_order_made() {
    for preview in UIS {
        let (mut h, ids) = editor(preview);
        open_adjust(&mut h, preview);
        drag_named_slider(&mut h, "Exposure");
        let exposure = edits(&h).0;
        press(&mut h, Key::Num4);
        drag_named_slider(&mut h, "Contrast");
        let contrast = edits(&h).1;
        let at = |h: &App| (edits(h), cull(h, ids[0]).0);
        let done = [
            ((0., 0.), 0),
            ((exposure, 0.), 0),
            ((exposure, 0.), 4),
            ((exposure, contrast), 4),
        ];
        assert_eq!(at(&h), done[3], "{}", name(preview));
        for expected in done[..3].iter().rev() {
            undo(&mut h);
            assert_eq!(at(&h), *expected, "{} undo", name(preview));
        }
        assert_eq!(timeline::available(h.state()), [false, true]);
        for expected in &done[1..] {
            redo(&mut h);
            assert_eq!(at(&h), *expected, "{} redo", name(preview));
        }
    }
}

#[test]
fn a_new_change_of_either_kind_ends_redo() {
    for preview in UIS {
        let (mut h, ids) = editor(preview);
        open_adjust(&mut h, preview);
        drag_named_slider(&mut h, "Exposure");
        undo(&mut h);
        press(&mut h, Key::Num2);
        redo(&mut h);
        assert_eq!(edits(&h).0, 0., "{}: the edit came back", name(preview));
        undo(&mut h);
        drag_named_slider(&mut h, "Contrast");
        redo(&mut h);
        assert_eq!(cull(&h, ids[0]).0, 0, "{}: the rating did", name(preview));
        // Nor in the library.
        h.state_mut().session.enter_module(Module::Library);
        settle(&mut h);
        redo(&mut h);
        assert_eq!(cull(&h, ids[0]).0, 0, "{}", name(preview));
    }
}

/// The photo rated may not be the one open. Its rating is undone, the open
/// photo and every other photo's edits are left alone, and the status says so.
#[test]
fn undo_reaches_a_rating_from_another_photo_but_never_its_edits() {
    for preview in UIS {
        let (mut h, ids) = editor(preview);
        open_adjust(&mut h, preview);
        drag_named_slider(&mut h, "Exposure");
        let exposure = edits(&h).0;
        press(&mut h, Key::Num5);
        h.state_mut().session.set_active(ids[1]);
        settle(&mut h);
        undo(&mut h);
        assert_eq!(cull(&h, ids[0]).0, 0, "{}", name(preview));
        assert_eq!(h.state().status, "Undid the rating change to 0.arw.");
        undo(&mut h);
        assert_eq!(h.state().session.active_id(), Some(ids[1]));
        let first = h.state().session.catalog.get(ids[0]).unwrap().unwrap();
        assert_eq!(first.develop.exposure, exposure, "{}", name(preview));
    }
}

#[test]
fn undo_with_nothing_to_undo_changes_nothing() {
    for preview in UIS {
        for module in [Module::Develop, Module::Library] {
            let (mut app, ids) = app_with_photos(1);
            app.session.enter_module(module);
            let mut h = launch(app, preview);
            assert_eq!(timeline::available(h.state()), [false, false]);
            undo(&mut h);
            redo(&mut h);
            assert_eq!(cull(&h, ids[0]), NONE, "{}", name(preview));
            assert_eq!(edits(&h), (0., 0.), "{}", name(preview));
        }
    }
}

#[test]
fn undo_after_the_rated_photo_is_gone_or_was_rated_again() {
    for preview in UIS {
        let (mut h, ids) = editor(preview);
        press(&mut h, Key::Num1);
        h.state_mut().session.set_active(ids[1]);
        settle(&mut h);
        press(&mut h, Key::Num2);
        h.state_mut().remove_from_catalog(&ids[1..]);
        settle(&mut h);
        undo(&mut h);
        assert_eq!(cull(&h, ids[0]).0, 0, "{}", name(preview));

        press(&mut h, Key::Num3);
        h.state_mut().set_rating(ids[0], 5);
        undo(&mut h);
        assert_eq!(cull(&h, ids[0]).0, 5, "{}", name(preview));
        assert!(h.state().status.contains("changed since"));
    }
}

/// Another program holds the catalog: nothing changes, and the same Undo works
/// once it lets go.
#[test]
fn a_failed_save_leaves_undo_usable_and_nothing_half_changed() {
    for preview in UIS {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("locked.rpedb");
        let catalog = Catalog::open(&path).unwrap();
        let id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
        let mut app = RpeApp::new(catalog);
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        let mut h = launch(app, preview);
        open_adjust(&mut h, preview);
        drag_named_slider(&mut h, "Exposure");
        let exposure = edits(&h).0;
        press(&mut h, Key::Num4);
        let blocker = Catalog::open(&path).unwrap();
        for expected in [4, 0] {
            batch::begin(&blocker).unwrap();
            let before = timeline::available(h.state());
            undo(&mut h);
            assert_eq!(cull(&h, id).0, expected, "{}", name(preview));
            assert_eq!(edits(&h).0, exposure, "{}", name(preview));
            assert_eq!(timeline::available(h.state()), before);
            assert!(h.state().status.starts_with("Couldn"));
            batch::commit(&blocker).unwrap();
            undo(&mut h);
        }
        assert_eq!(cull(&h, id).0, 0, "{}", name(preview));
        assert_eq!(edits(&h).0, 0., "{}", name(preview));
        press_with(&mut h, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(edits(&h).0, exposure, "{}", name(preview));
    }
}
