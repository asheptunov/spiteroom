use super::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos, fake_asset};
use egui_kittest::{kittest::Queryable, Harness};
use rpe_core::test_support::saved_in_v2_0;

fn harness(app: RpeApp) -> Harness<'static, RpeApp> {
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            app.develop_profile_controls(ui);
            app.record_history(ui.ctx());
            dialog(app, ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(550., 490.));
    h.run();
    h
}

#[test]
fn cancel_when_opener_lens_has_closed() {
    let (app, _) = app_in_develop();
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            if app.develop.process_prompt.is_none()
                && !ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(Id::new("closed")).unwrap_or_default())
            {
                controls(app, ui);
            } else {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(Id::new("closed"), true));
            }
            dialog(app, ui.ctx());
        },
        app,
    );
    h.run();
    h.get_by_label("Use V2…").click();
    h.run();
    assert!(h.query_by_label("Use V2…").is_none());
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.state().develop.process_prompt.is_none());
    assert_eq!(
        h.state().develop.working().process_version,
        ProcessVersion::V1
    );
}

#[test]
fn smooth_vibrance_is_an_independent_camera_choice_for_photo_and_mask() {
    for (gallery, theme) in [
        (false, egui::Theme::Light),
        (true, egui::Theme::Dark),
        (true, egui::Theme::Light),
        (false, egui::Theme::Dark),
    ] {
        for local in [false, true] {
            let (mut app, _) = app_in_develop();
            if local {
                app.enter_mask_mode();
                app.add_brush_mask();
            }
            let mut h = Harness::new_ui_state(
                move |ui, app: &mut RpeApp| {
                    if local {
                        if app.masking_local_adjustments(ui, 0, false, "Color adjustments") {
                            app.stage_working(rpe_catalog::DevelopAction::Mask);
                        }
                    } else if app.color_controls(ui, false) {
                        app.stage_working(rpe_catalog::DevelopAction::Auto);
                    }
                    app.record_history(ui.ctx());
                },
                app,
            );
            crate::v2::enable(&h.ctx, gallery);
            h.ctx.set_theme(theme);
            h.set_size(egui::vec2(265., 640.));
            h.run();
            let label = "Smooth Vibrance";
            assert!(h.query_by_label(label).is_none());
            let app = h.state_mut();
            let edit = app.develop.working_mut();
            saved_in_v2_0(edit);
            edit.set_profile(rpe_core::Profile::Linear);
            app.commit_edit();
            h.run();
            assert!(h.query_by_label(label).is_none());
            let app = h.state_mut();
            let edit = app.develop.working_mut();
            edit.set_profile(rpe_core::Profile::Camera);
            if local {
                edit.masks[0].adjustments.vibrance = 50.;
            } else {
                edit.vibrance = 50.;
            }
            app.commit_edit();
            h.run();
            let before = h.state().develop.working().clone();
            let control = h.get_by_label(label);
            assert!(control.rect().right() <= 265.);
            control.focus();
            h.run();
            assert!(h.query_by_label(VIBRANCE_HELP).is_some());
            h.key_press(egui::Key::Space);
            h.run();
            let mut expected = before.clone();
            if local {
                expected.masks[0].adjustments.smooth_vibrance = true;
            } else {
                expected.smooth_vibrance = true;
            }
            assert_eq!(h.state().develop.working(), &expected);
            h.state_mut().undo();
            h.run();
            assert_eq!(h.state().develop.working(), &before);
            h.state_mut().redo();
            h.run();
            assert_eq!(h.state().develop.working(), &expected);
            h.get_by_label(label).click();
            h.run();
            assert_eq!(h.state().develop.working(), &before);
        }
    }
}

#[test]
fn adaptive_dehaze_is_keyboard_accessible_and_undoable_in_v2() {
    let (app, _) = app_in_develop();
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            if app.color_controls(ui, false) {
                app.stage_working(rpe_catalog::DevelopAction::Auto);
            }
            app.record_history(ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(480., 550.));
    h.run();
    assert!(h.query_by_label("Adaptive Dehaze").is_none());
    saved_in_v2_0(h.state_mut().develop.working_mut());
    h.state_mut().commit_edit();
    h.run();
    h.get_by_label("Adaptive Dehaze").focus();
    h.run();
    h.key_press(egui::Key::Space);
    h.run();
    assert!(h.state().develop.working().uses_spatial_dehaze());
    assert!(h.state().develop.working().scene_haze);
    assert!(h.state().develop.working().scene_dehaze);
    h.state_mut().undo();
    assert!(!h.state().develop.working().uses_spatial_dehaze());
    assert!(!h.state().develop.working().scene_haze);
    assert!(!h.state().develop.working().scene_dehaze);
    assert_eq!(
        h.state().develop.working().process_version,
        ProcessVersion::V2
    );
}

#[test]
fn adaptive_tone_is_an_undoable_v2_choice() {
    let (app, _) = app_in_develop();
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            if app.light_controls(ui, false) {
                app.stage_working(rpe_catalog::DevelopAction::Auto);
            }
            app.record_history(ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(420., 510.));
    h.run();
    assert!(h.query_by_label("Adaptive tone").is_none());
    saved_in_v2_0(h.state_mut().develop.working_mut());
    h.state_mut().commit_edit();
    h.run();
    h.get_by_label("Adaptive tone").click();
    h.run();
    assert!(h.state().develop.working().uses_local_tone());
    h.state_mut().undo();
    assert!(!h.state().develop.working().uses_adaptive_tone());
    h.state_mut().redo();
    assert!(h.state().develop.working().uses_local_tone());
    assert_eq!(
        h.state().develop.working().process_version,
        ProcessVersion::V2
    );
}

#[test]
fn keyboard_open_cancel_and_escape_leave_history_untouched() {
    let (app, _) = app_in_develop();
    let mut h = harness(app);
    let count = h.state().develop.develop_history.len();
    for key in [egui::Key::Escape, egui::Key::Enter] {
        h.get_by_label("Use V2…").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.get_by_label("Cancel").is_focused());
        assert!(h.query_by_label(CLOSE_OLDER).is_some());
        h.key_press(key);
        h.run();
        assert!(h.state().develop.process_prompt.is_none());
        assert_eq!(
            h.state().develop.working().process_version,
            ProcessVersion::V1
        );
        assert_eq!(h.state().develop.develop_history.len(), count);
    }
}

#[test]
fn confirm_changes_only_this_photo_and_undo_keeps_catalog_upgrade() {
    let (mut app, ids) = app_with_photos(2);
    app.develop.working_mut().shadows = 48.;
    app.commit_edit();
    let before = app.develop.working().clone();
    let mut h = harness(app);
    h.get_by_label("Use V2…").click();
    h.run();
    assert_eq!(h.state().develop.working(), &before);
    h.get_by_label("Use V2").click();
    h.run();
    assert!(h.query_by_label("V2").is_some());
    assert!(h.query_by_label("Use V2…").is_none());
    let after = h.state().develop.working().clone();
    assert_eq!(after.process_version, ProcessVersion::V2);
    assert_eq!(after.shadows, 48.);
    assert_eq!(h.state().asset(ids[0]).unwrap().develop, after);
    assert_eq!(
        h.state()
            .session
            .catalog
            .get(ids[1])
            .unwrap()
            .unwrap()
            .develop
            .process_version,
        ProcessVersion::V1
    );
    h.state_mut().undo();
    h.run();
    assert_eq!(h.state().develop.working(), &before);
    h.get_by_label("Use V2…").click();
    h.run();
    assert!(h.query_by_label(CLOSE_OLDER).is_none());
    h.get_by_label("Cancel").click();
    h.run();
    h.state_mut().redo();
    h.run();
    assert_eq!(h.state().develop.working(), &after);
}

#[test]
fn photo_switch_discards_confirmation() {
    let (app, ids) = app_with_photos(2);
    let mut h = harness(app);
    h.get_by_label("Use V2…").click();
    h.run();
    assert!(h.state().develop.process_prompt.is_some());
    h.state_mut().session.set_active(ids[1]);
    h.state_mut().sync_working();
    h.run();
    assert!(h.state().develop.process_prompt.is_none());
    assert_eq!(
        h.state().develop.working().process_version,
        ProcessVersion::V1
    );
}

#[test]
fn blocked_backup_leaves_no_pending_edit_for_a_later_frame() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("catalog.rpedb");
    let (cat, _) = rpe_catalog::management::create_catalog(&path).unwrap();
    let id = cat.insert_asset(&fake_asset()).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    let backups = rpe_catalog::backup::backups_dir(&path);
    if backups.exists() {
        std::fs::rename(&backups, temp.path().join("scheduled")).unwrap();
    }
    std::fs::write(&backups, b"occupied").unwrap();
    let mut h = harness(app);
    h.get_by_label("Use V2…").click();
    h.run();
    h.get_by_label("Use V2").click();
    h.run();
    assert!(h.query_by_label("Show details").is_some());
    std::fs::remove_file(&backups).unwrap();
    h.get_by_label("Cancel").click();
    h.run();
    h.state_mut().develop.working_mut().exposure = 0.5;
    h.run();
    let saved = h.state().session.catalog.get(id).unwrap().unwrap().develop;
    assert_eq!(saved.process_version, ProcessVersion::V1);
    assert_eq!(saved.exposure, 0.5);
    assert_eq!(h.state().develop.working(), &saved);
    assert_eq!(h.state().asset(id).unwrap().develop, saved);
    assert_eq!(h.state().develop.history.undo.len(), 1);
}

/// New V2 edits have every improvement built in. Edits from 0.6.0 choose each.
#[test]
fn only_edits_from_0_6_0_show_a_switch_for_each_improvement() {
    let photo = [
        "Adaptive tone",
        "Smooth Vibrance",
        "Adaptive Dehaze",
        "Recover fine detail",
        "Precision sharpening",
    ];
    for gallery in [false, true] {
        for old in [false, true] {
            for mask in [false, true] {
                let (mut app, _) = app_in_develop();
                let edit = app.develop.working_mut();
                if old {
                    saved_in_v2_0(edit);
                } else {
                    edit.upgrade_process();
                }
                if mask {
                    app.enter_mask_mode();
                    app.add_brush_mask();
                }
                let mut h = Harness::new_ui_state(
                    move |ui, app: &mut RpeApp| {
                        if mask {
                            app.masking_local_adjustments(ui, 0, false, "Color adjustments");
                        } else {
                            app.light_controls(ui, false);
                            app.color_controls(ui, false);
                            app.develop_detail_controls(ui, false);
                        }
                    },
                    app,
                );
                v2::enable(&h.ctx, gallery);
                h.set_size(egui::vec2(400., 2400.));
                h.run();
                assert!(h.query_all_by_label("Vibrance").count() > 0);
                let labels = if mask { &photo[1..2] } else { &photo[..] };
                for label in labels {
                    assert_eq!(
                        h.query_all_by_label(label).count() > 0,
                        old,
                        "{label}, New UI {gallery}, mask {mask}"
                    );
                }
            }
        }
    }
}
