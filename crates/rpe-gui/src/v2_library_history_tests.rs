//! #527: one logical batch undo for actions on several photos.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use rpe_core::DevelopSettings;

fn launch_on(preview: bool, module: Module) -> (App, Vec<AssetId>) {
    let (mut app, ids) = app_with_photos(3);
    app.session.set_active(ids[0]);
    app.session.enter_module(module);
    (launch(app, preview), ids)
}

fn ratings(h: &App, ids: &[AssetId]) -> Vec<u8> {
    let catalog = &h.state().session.catalog;
    ids.iter()
        .map(|&id| catalog.get(id).unwrap().unwrap().cull.rating)
        .collect()
}

fn back_to_library(h: &mut App, preview: bool) {
    let label = if preview { "Back" } else { "Library" };
    let button = h
        .get_by_role_and_label(egui::accesskit::Role::Button, label)
        .rect();
    click_at(h, button.center());
    assert_eq!(h.state().session.module(), Module::Library);
}

/// Number keys rate in the editor only, so the batch starts there.
#[test]
fn a_batch_rating_is_one_undo_that_restores_each_photos_own_rating() {
    for preview in UIS {
        let (mut h, ids) = launch_on(preview, Module::Develop);
        h.state_mut().set_rating(ids[0], 1);
        h.state_mut().set_rating(ids[1], 2);
        press_with(&mut h, Key::A, Modifiers::COMMAND);
        press(&mut h, Key::Num5);
        assert_eq!(ratings(&h, &ids), [5, 5, 5], "{}", name(preview));
        back_to_library(&mut h, preview);
        undo(&mut h);
        assert_eq!(ratings(&h, &ids), [1, 2, 0], "{}", name(preview));
        redo(&mut h);
        assert_eq!(ratings(&h, &ids), [5, 5, 5], "{}", name(preview));
    }
}

#[test]
fn batch_undo_keeps_a_later_change_and_reports_it() {
    for preview in UIS {
        let (mut h, ids) = launch_on(preview, Module::Develop);
        press_with(&mut h, Key::A, Modifiers::COMMAND);
        press(&mut h, Key::Num4);
        h.state_mut().set_rating(ids[1], 2);
        back_to_library(&mut h, preview);
        undo(&mut h);
        assert_eq!(ratings(&h, &ids), [0, 2, 0], "{}", name(preview));
        assert_eq!(
            h.state().status,
            "Could not undo 1 photo changed since: 1.arw.",
            "{}",
            name(preview)
        );
    }
}

#[test]
fn tagging_several_photos_in_classic_library_is_one_undo() {
    let (mut h, ids) = launch_on(false, Module::Library);
    press_with(&mut h, Key::A, Modifiers::COMMAND);
    press(&mut h, Key::T);
    h.input_mut().events.push(egui::Event::Text("sky".into()));
    settle(&mut h);
    press(&mut h, Key::Enter);
    let tagged = |h: &App| {
        let catalog = &h.state().session.catalog;
        ids.iter()
            .filter(|&&id| !catalog.tags_for(id).unwrap().is_empty())
            .count()
    };
    assert_eq!(tagged(&h), 3);
    press(&mut h, Key::Escape);
    undo(&mut h);
    assert_eq!(tagged(&h), 0);
    redo(&mut h);
    assert_eq!(tagged(&h), 3);
}
fn members(h: &App) -> Vec<AssetId> {
    let all = rpe_catalog::collections::list(&h.state().session.catalog).unwrap();
    all.groups[&1].1.iter().copied().collect()
}

#[test]
fn adding_to_a_collection_is_one_undo_that_keeps_earlier_members() {
    let (mut h, ids) = launch_on(true, Module::Library);
    rpe_catalog::collections::create(&h.state().session.catalog, "Birds", &ids[..1]).unwrap();
    albums::refresh(h.state_mut());
    h.state_mut().review.add = Some(albums::Dialog::Choose(ids.clone()));
    settle(&mut h);
    click(&mut h, "Birds");
    assert_eq!(members(&h), ids);
    undo(&mut h);
    assert_eq!(members(&h), ids[..1]);
    redo(&mut h);
    assert_eq!(members(&h), ids);
}

#[test]
fn pasting_edits_onto_several_photos_is_one_undo() {
    let (mut app, ids) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    app.develop.working_mut().exposure = 1.0;
    app.commit_edit();
    let own = [1.0, 0.25, -0.5];
    for (&id, exposure) in ids.iter().zip(own).skip(1) {
        let settings = DevelopSettings {
            exposure,
            ..Default::default()
        };
        let catalog = &app.session.catalog;
        let version = catalog.active_develop_version(id).unwrap();
        catalog
            .commit_develop(version.id, &settings, DevelopAction::Auto)
            .unwrap();
    }
    app.reload_assets();
    let mut h = launch(app, true);

    let chord = Modifiers::COMMAND | Modifiers::SHIFT;
    press_with(&mut h, Key::B, chord);
    let copy = h
        .get_by_role_and_label(egui::accesskit::Role::Button, "Copy edits")
        .rect();
    click_at(&mut h, copy.center());
    press_with(&mut h, Key::A, Modifiers::COMMAND);
    press_with(&mut h, Key::P, chord);
    let exposures = |h: &App| -> Vec<f32> {
        let catalog = &h.state().session.catalog;
        ids.iter()
            .map(|&id| catalog.get(id).unwrap().unwrap().develop.exposure)
            .collect()
    };
    assert_eq!(exposures(&h), [1.0, 1.0, 1.0]);
    undo(&mut h);
    assert_eq!(exposures(&h), [1.0, 0.25, -0.5]);
    assert_eq!(h.state().develop.working().exposure, 1.0);
    redo(&mut h);
    assert_eq!(exposures(&h), [1.0, 1.0, 1.0]);
}

#[test]
fn develop_label_and_exposure_undo_in_order_from_shortcut_and_toolbar() {
    use egui::accesskit::Role;
    for toolbar in [false, true] {
        let (mut app, ids) = app_with_photos(1);
        app.develop.working_mut().exposure = 1.25;
        app.commit_edit();
        let mut h = launch(app, true);
        press(&mut h, Key::Num6);
        let read = |h: &App| h.state().session.catalog.get(ids[0]).unwrap().unwrap();
        assert_eq!(read(&h).cull.label, ColorLabel::Red);
        let travel = |h: &mut App| {
            if toolbar {
                let button = h.get_by_role_and_label(Role::Button, "Undo").rect();
                click_at(h, button.center());
            } else {
                undo(h);
            }
        };
        travel(&mut h);
        assert_eq!(read(&h).cull.label, ColorLabel::None);
        assert_eq!(read(&h).develop.exposure, 1.25);
        travel(&mut h);
        assert_eq!(read(&h).develop.exposure, 0.);
    }
}

#[test]
fn develop_paste_undo_restores_every_affected_photo_as_one_edit() {
    use egui::accesskit::Role;
    for (batch, change_version, before_paste) in [
        (false, false, 0.),
        (true, false, 0.25),
        (true, true, 0.25),
        (true, false, 1.25),
    ] {
        let (mut app, ids) = app_with_photos(3);
        app.develop.working_mut().exposure = 1.25;
        app.commit_edit();
        let mut h = launch(app, true);
        let chord = Modifiers::COMMAND | Modifiers::SHIFT;
        press_with(&mut h, Key::B, chord);
        let copy = h.get_by_role_and_label(Role::Button, "Copy edits").rect();
        click_at(&mut h, copy.center());
        if batch {
            h.state_mut().session.select(ids[1..].to_vec());
        } else {
            h.state_mut().session.select_single(ids[1]);
        }
        settle(&mut h);
        h.state_mut().develop.working_mut().exposure = before_paste;
        press_with(&mut h, Key::P, chord);
        let exposures = |h: &App| {
            ids.iter()
                .map(|&id| {
                    h.state()
                        .session
                        .catalog
                        .get(id)
                        .unwrap()
                        .unwrap()
                        .develop
                        .exposure
                })
                .collect::<Vec<_>>()
        };
        let pasted = [1.25, 1.25, if batch { 1.25 } else { 0. }];
        assert_eq!(exposures(&h), pasted, "paste: batch={batch}");
        assert_eq!(h.state().develop.working().exposure, 1.25);
        h.state_mut().develop.working_mut().exposure = 2.;
        h.state_mut().commit_edit();
        undo(&mut h);
        assert_eq!(exposures(&h), pasted, "newer edit: batch={batch}");
        undo(&mut h);
        assert_eq!(
            exposures(&h),
            [1.25, before_paste, 0.],
            "undo: batch={batch}"
        );
        assert_eq!(h.state().develop.working().exposure, before_paste);
        if batch {
            undo(&mut h);
            assert_eq!(
                exposures(&h),
                [1.25, 0., 0.],
                "pending edit undoes separately"
            );
        }
        assert!(!crate::timeline::available(h.state())[0], "duplicate undo");
        if batch {
            redo(&mut h);
            assert_eq!(exposures(&h), [1.25, before_paste, 0.]);
        }
        redo(&mut h);
        assert_eq!(exposures(&h), pasted, "redo: batch={batch}");
        assert_eq!(h.state().develop.working().exposure, 1.25);
        if batch && before_paste != 1.25 {
            let catalog = &h.state().session.catalog;
            let version = catalog.active_develop_version(ids[2]).unwrap();
            let preserved = if change_version {
                let alternative = catalog.create_develop_version(ids[2]).unwrap();
                assert_ne!(alternative.id, version.id);
                alternative.develop.exposure
            } else {
                let mut changed = version.develop;
                changed.exposure = -0.75;
                catalog
                    .commit_develop(version.id, &changed, DevelopAction::Auto)
                    .unwrap();
                changed.exposure
            };
            undo(&mut h);
            assert_eq!(exposures(&h), [1.25, before_paste, preserved]);
            assert!(h.state().status.contains("Could not undo 1 photo"));
            redo(&mut h);
            assert_eq!(exposures(&h), [1.25, 1.25, preserved]);
        }
    }
}

#[test]
fn develop_paste_history_retries_undo_and_redo_after_transient_write_errors() {
    use egui::accesskit::Role;

    let (mut app, ids) = app_with_photos(3);
    app.develop.working_mut().exposure = 1.25;
    app.commit_edit();
    let mut h = launch(app, true);
    let chord = Modifiers::COMMAND | Modifiers::SHIFT;
    press_with(&mut h, Key::B, chord);
    let copy = h.get_by_role_and_label(Role::Button, "Copy edits").rect();
    click_at(&mut h, copy.center());
    h.state_mut().session.select(ids[1..].to_vec());
    settle(&mut h);
    press_with(&mut h, Key::P, chord);

    let values = |h: &App| {
        ids[1..]
            .iter()
            .map(|&id| {
                h.state()
                    .session
                    .catalog
                    .get(id)
                    .unwrap()
                    .unwrap()
                    .develop
                    .exposure
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(values(&h), [1.25, 1.25]);
    for (act, before, after, verb) in [
        (undo as fn(&mut App), [1.25; 2], [0.; 2], "undo"),
        (redo as fn(&mut App), [0.; 2], [1.25; 2], "redo"),
    ] {
        // A transaction on this disposable connection allows reads but causes
        // commit_develop's nested write transaction to fail deterministically.
        rpe_catalog::batch::begin(&h.state().session.catalog).unwrap();
        act(&mut h);
        rpe_catalog::batch::commit(&h.state().session.catalog).unwrap();
        assert_eq!(values(&h), before);
        assert!(h
            .state()
            .status
            .contains(&format!("Could not {verb} edits for 2 photos. Try again.")));
        act(&mut h);
        assert_eq!(values(&h), after);
        assert!(!h.state().status.contains("Try again"));
    }
}
