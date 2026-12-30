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
    h.get_by_label("Upgrade to V2…").click();
    h.run();
    assert!(h.query_by_label("Upgrade to V2…").is_none());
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
        h.get_by_label("Upgrade to V2…").focus();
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

fn process(h: &Harness<'static, RpeApp>, id: crate::AssetId) -> ProcessVersion {
    let saved = h.state().session.catalog.get(id).unwrap().unwrap();
    assert_eq!(h.state().asset(id).unwrap().develop, saved.develop);
    saved.develop.process_version
}

fn ask(h: &mut Harness<'static, RpeApp>, answer: &str) {
    h.get_by_label("Upgrade to V2…").click();
    h.run();
    h.get_by_label(answer).click();
    h.step();
    // A catalog on disk upgrades on another thread.
    for _ in 0..500 {
        let prompt = h.state().develop.process_prompt.as_ref();
        if !prompt.is_some_and(Prompt::upgrading) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.step();
    }
    h.run();
}

#[test]
fn only_this_photo_keeps_its_edits_beside_a_new_version() {
    let (mut app, ids) = app_with_photos(2);
    app.develop.working_mut().shadows = 48.;
    app.commit_edit();
    let before = app.develop.working().clone();
    let mut h = harness(app);
    ask(&mut h, PHOTO);
    assert!(h.query_by_label("V2").is_some());
    assert!(h.query_by_label("Upgrade to V2…").is_none());
    let after = h.state().develop.working().clone();
    assert_eq!(after.process_version, ProcessVersion::V2);
    assert_eq!(after.shadows, 48.);
    assert_eq!(process(&h, ids[1]), ProcessVersion::V1);
    let versions = h.state().develop.develop_versions.clone();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].develop, before);
    assert_eq!(versions[1].name, "V2");
    assert_eq!(h.state().develop.working_version, Some(versions[1].id));

    h.state_mut().select_version(versions[0].id);
    h.run();
    assert_eq!(h.state().develop.working(), &before);
    // The catalog has not been asked about, but its format is new already.
    h.get_by_label("Upgrade to V2…").click();
    h.run();
    assert!(h.query_by_label(CLOSE_OLDER).is_none());
}

#[test]
fn a_photo_without_edits_switches_in_place_and_can_be_undone() {
    let (app, ids) = app_with_photos(2);
    let mut h = harness(app);
    ask(&mut h, PHOTO);
    assert_eq!(process(&h, ids[0]), ProcessVersion::V2);
    assert_eq!(process(&h, ids[1]), ProcessVersion::V1);
    assert_eq!(h.state().develop.develop_versions.len(), 1);
    assert!(h.state().status.starts_with("Upgraded 1 photo to V2."));
    h.state_mut().undo();
    h.run();
    assert_eq!(process(&h, ids[0]), ProcessVersion::V1);
    h.state_mut().redo();
    h.run();
    assert_eq!(process(&h, ids[0]), ProcessVersion::V2);
}

#[test]
fn one_answer_covers_the_catalog_and_edited_photos_wait() {
    let (mut app, ids) = app_with_photos(4);
    let edited = rpe_core::DevelopSettings {
        exposure: 0.5,
        ..Default::default()
    };
    for id in &ids[2..] {
        app.session.catalog.update_develop(*id, &edited).unwrap();
    }
    app.reload_assets();
    let mut h = harness(app);
    ask(&mut h, CATALOG);
    assert_eq!(
        ids.iter().map(|id| process(&h, *id)).collect::<Vec<_>>(),
        [
            ProcessVersion::V2,
            ProcessVersion::V2,
            ProcessVersion::V1,
            ProcessVersion::V1
        ]
    );
    assert!(h.state().status.starts_with("Upgraded 2 photos to V2."));
    // The open photo's editor holds the new settings, so an edit keeps them.
    h.state_mut().develop.working_mut().contrast = 10.;
    h.run();
    assert_eq!(process(&h, ids[0]), ProcessVersion::V2);

    // An edited photo now switches with one click, into its own version.
    h.state_mut().session.set_active(ids[2]);
    h.state_mut().sync_working();
    h.run();
    assert_eq!(h.state().develop.working(), &edited);
    h.get_by_label("Upgrade to V2").click();
    h.run();
    assert!(h.state().develop.process_prompt.is_none());
    assert_eq!(process(&h, ids[2]), ProcessVersion::V2);
    assert_eq!(h.state().develop.develop_versions[0].develop, edited);
    assert_eq!(process(&h, ids[3]), ProcessVersion::V1);
}

#[test]
fn choosing_the_catalog_from_an_edited_photo_switches_it_too() {
    let (mut app, ids) = app_with_photos(2);
    app.develop.working_mut().shadows = 48.;
    app.commit_edit();
    let mut h = harness(app);
    ask(&mut h, CATALOG);
    assert!(ids.iter().all(|id| process(&h, *id) == ProcessVersion::V2));
    let versions = &h.state().develop.develop_versions;
    assert_eq!(versions[0].develop.process_version, ProcessVersion::V1);
    assert_eq!(versions[1].name, "V2");
}

#[test]
fn catalog_settings_show_and_change_the_choice() {
    let label = "Use V2 for new photos";
    for gallery in [false, true] {
        let (app, ids) = app_with_photos(2);
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                setting(app, ui);
                dialog(app, ui.ctx());
            },
            app,
        );
        v2::enable(&h.ctx, gallery);
        h.set_size(egui::vec2(550., 490.));
        h.run();
        let choice = |h: &Harness<RpeApp>| v2_choice::read(&h.state().session.catalog).unwrap();
        h.get_by_label(label).click();
        h.run();
        assert_eq!(choice(&h), None, "asks first");
        assert!(h.query_by_label(PHOTO).is_none());
        h.get_by_label("Cancel").click();
        h.run();
        assert_eq!(choice(&h), None);
        h.get_by_label(label).click();
        h.run();
        h.get_by_label(CATALOG).click();
        h.run();
        assert_eq!(choice(&h), Some(true));
        assert!(ids.iter().all(|id| process(&h, *id) == ProcessVersion::V2));
        h.get_by_label(label).click();
        h.run();
        assert_eq!(choice(&h), Some(false));
        assert!(ids.iter().all(|id| process(&h, *id) == ProcessVersion::V2));
    }
}

#[test]
fn photo_switch_discards_confirmation() {
    let (app, ids) = app_with_photos(2);
    let mut h = harness(app);
    h.get_by_label("Upgrade to V2…").click();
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
    ask(&mut h, CATALOG);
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
