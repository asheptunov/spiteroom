use super::*;
use crate::{smoke_helpers::fake_asset_n, transfer, Module, SnapshotSource};
use egui_kittest::{kittest::Queryable, Harness};
use rpe_core::V2Minor;
use std::fs;
use tempfile::TempDir;

#[path = "../../rpe-catalog/tests/support/dcp_fixture.rs"]
mod synthetic;
use synthetic::fixture;

fn setup() -> (TempDir, RpeApp, Vec<AssetId>, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("catalog.rpedb");
    let (cat, _) = rpe_catalog::management::create_catalog(&path).unwrap();
    let mut ids = vec![];
    // Catalog metadata is deliberately identical. Only the DNG tag identifies
    // the incompatible camera. The fourth photo is still V1.
    for i in 0..4 {
        let mut asset = fake_asset_n(i);
        asset.filename = format!("{i}.dng");
        asset.path = temp.path().join(&asset.filename);
        let model = if i == 2 {
            "Other Camera"
        } else {
            "Test Camera"
        };
        fs::write(&asset.path, fixture(false, model)).unwrap();
        let id = cat.insert_asset(&asset).unwrap();
        if i != 3 {
            cat.upgrade_process(cat.primary_version(id).unwrap().id)
                .unwrap();
        }
        ids.push(id);
    }
    let profile = temp.path().join("selected.dcp");
    fs::write(&profile, fixture(true, "Test Camera")).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    (temp, app, ids, profile)
}

fn harness(app: RpeApp, file: Option<PathBuf>) -> Harness<'static, RpeApp> {
    // The animated Copy sections and profile dropdown can both change scrollbar
    // visibility. Wait for layout to settle and still fail on a repaint loop.
    let mut h = Harness::builder().with_max_steps(16).build_ui_state(
        move |ui, app: &mut RpeApp| {
            controls(app, ui, || file.clone());
            app.record_history(ui.ctx());
            transfer::dialog(ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(335., 640.));
    h.run();
    h
}

#[test]
fn import_clear_and_undo_are_one_history_step_each() {
    let (_temp, app, ids, file) = setup();
    let before = app.develop.develop_history.len();
    let mut h = harness(app, Some(file.clone()));
    h.get_by_label(IMPORT).focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    let next = h.state().develop.working().profile;
    assert!(matches!(next, Profile::Dcp(_)), "{}", h.state().status);
    assert_eq!(h.state().develop.develop_history.len(), before + 1);
    assert_eq!(h.state().develop.develop_history[0].action_key, "profile");
    assert_eq!(
        h.state().develop.develop_history[0].label,
        "Applied local camera profile"
    );
    assert_eq!(label(h.state(), &h.ctx, next), "Test Profile");
    fs::remove_file(file).unwrap();
    h.get_by_label("Clear profile").click();
    h.run();
    assert_eq!(h.state().develop.working().profile, Profile::Camera);
    assert_eq!(h.state().develop.develop_history.len(), before + 2);
    h.state_mut().undo();
    h.run();
    assert_eq!(h.state().develop.working().profile, next);
    assert_eq!(h.state().asset(ids[0]).unwrap().develop.profile, next);
    h.state_mut().redo();
    h.run();
    assert_eq!(h.state().develop.working().profile, Profile::Camera);
    apply(h.state_mut(), next, None).unwrap();
    assert_eq!(h.state().develop.working().profile, next);
    h.state_mut().session.set_active(ids[3]);
    h.state_mut().sync_working();
    h.run();
    assert!(h.query_by_label(IMPORT).is_none());
    assert!(h.query_by_label("Clear profile").is_none());
}

#[test]
fn wide_editing_follows_linear_and_survives_undo() {
    const WIDE: &str = "ProPhoto RGB";
    for preview in [false, true] {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let (_temp, app, ids, _file) = setup();
            let mut h = harness(app, None);
            crate::v2::enable(&h.ctx, preview);
            h.ctx.set_theme(theme);
            h.set_size(egui::vec2(265., 540.));
            h.run();
            assert!(h.query_by_label(WIDE).is_none());
            let combo = egui::accesskit::Role::ComboBox;
            h.get_by_role(combo).click();
            h.run();
            h.get_by_label("Linear (none)").click();
            h.run();
            let before = h.state().develop.develop_history.len();
            let control = h.get_by_label(WIDE);
            assert!(control.rect().right() <= 265.);
            control.focus();
            h.run();
            assert!(h.query_by_label(SPACE_HELP).is_some());
            h.key_press(egui::Key::Space);
            h.run();
            assert!(h.state().develop.working().uses_wide_linear());
            assert!(h
                .state()
                .session
                .catalog
                .get(ids[0])
                .unwrap()
                .unwrap()
                .develop
                .uses_wide_linear());
            assert_eq!(h.state().develop.develop_history.len(), before + 1);
            assert_eq!(
                h.state().develop.develop_history[0].action_key,
                "working_space"
            );
            h.state_mut().undo();
            h.run();
            assert!(!h.state().develop.working().uses_wide_linear());
            h.state_mut().redo();
            h.run();
            assert!(h.state().develop.working().uses_wide_linear());
            h.get_by_label(WIDE).click();
            h.run();
            assert!(!h.state().develop.working().uses_wide_linear());
            h.state_mut().undo();
            h.run();
            h.get_by_role(combo).click();
            h.run();
            h.get_by_label("Camera default").click();
            h.run();
            assert!(h.query_by_label(WIDE).is_none());
            assert_eq!(
                h.state().develop.working().working_space,
                WorkingSpace::LinearSrgb
            );
            h.state_mut().undo();
            h.run();
            assert!(h.state().develop.working().uses_wide_linear());
            h.state_mut().session.set_active(ids[3]);
            h.state_mut().sync_working();
            apply(h.state_mut(), Profile::Linear, None).unwrap();
            h.run();
            assert!(h.query_by_label(WIDE).is_none());
        }
    }
}

#[test]
fn camera_tone_is_saved_undoable_and_cleared_with_the_profile() {
    for (preview, theme) in [
        (false, egui::Theme::Light),
        (true, egui::Theme::Dark),
        (false, egui::Theme::Dark),
        (true, egui::Theme::Light),
    ] {
        let (_temp, mut app, ids, file) = setup();
        apply(&mut app, Profile::Camera, Some(&file)).unwrap();
        let mut h = harness(app, None);
        crate::v2::enable(&h.ctx, preview);
        h.ctx.set_theme(theme);
        h.set_size(egui::vec2(265., 540.));
        h.run();
        let before = h.state().develop.develop_history.len();
        assert!(!h.state().develop.working().dcp_camera_tone);
        assert!(h.state().develop.working().dcp_highlights);
        let control = h.get_by_label("Camera tone");
        assert!(control.rect().right() <= 265.);
        control.focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.run();
        assert!(h.state().develop.working().dcp_camera_tone);
        assert!(
            h.state()
                .session
                .catalog
                .get(ids[0])
                .unwrap()
                .unwrap()
                .develop
                .dcp_camera_tone
        );
        let history = &h.state().develop.develop_history;
        assert_eq!(history.len(), before + 1);
        assert_eq!(history[0].label, "Camera tone on");
        // V2.1 places hues itself. V2.0 edits still offer the choice.
        assert_eq!(h.state().develop.working().v2_minor, V2Minor::LATEST);
        assert!(h.query_by_label("Preserve hue").is_none());
        h.state_mut().develop.working_mut().v2_minor = V2Minor::V2_0;
        h.state_mut().commit_edit();
        h.run();
        let hue = h.get_by_label("Preserve hue");
        assert!(hue.rect().right() <= 265.);
        hue.focus();
        h.run();
        assert!(h.query_by_label(HUE_HELP).is_some());
        h.key_press(egui::Key::Space);
        h.run();
        assert!(h.state().develop.working().dcp_preserve_hue);
        assert!(
            h.state()
                .session
                .catalog
                .get(ids[0])
                .unwrap()
                .unwrap()
                .develop
                .dcp_preserve_hue
        );
        assert_eq!(
            h.state().develop.develop_history[0].label,
            "Preserve hue on"
        );
        h.state_mut().undo();
        h.run();
        assert!(!h.state().develop.working().dcp_preserve_hue);
        h.state_mut().undo();
        h.run();
        assert_eq!(h.state().develop.working().v2_minor, V2Minor::LATEST);
        h.state_mut().undo();
        h.run();
        assert!(!h.state().develop.working().dcp_camera_tone);
        assert!(h.query_by_label("Preserve hue").is_none());
        h.state_mut().redo();
        h.run();
        assert!(h.state().develop.working().dcp_camera_tone);
        assert!(h.query_by_label("Preserve hue").is_none());
        h.state_mut().redo();
        h.state_mut().redo();
        h.run();
        assert!(h.query_by_label("Preserve hue").is_some());
        assert!(h.state().develop.working().dcp_preserve_hue);
        h.get_by_label("Clear profile").click();
        h.run();
        assert!(h.query_by_label("Camera tone").is_none());
        assert!(!h.state().develop.working().dcp_camera_tone);
        assert!(!h.state().develop.working().dcp_highlights);
        assert!(!h.state().develop.working().dcp_preserve_hue);
        assert!(h.query_by_label("Preserve hue").is_none());
        assert_eq!(h.state().develop.develop_history[0].action_key, "profile");
        h.state_mut().undo();
        h.run();
        assert!(h.state().develop.working().dcp_camera_tone);
        assert!(h.state().develop.working().dcp_preserve_hue);
        h.get_by_label("Camera tone").click();
        h.run();
        assert!(h.query_by_label("Preserve hue").is_none());
        assert_eq!(
            h.state().develop.develop_history[0].label,
            "Camera tone off"
        );
    }
}

#[test]
fn camera_tone_stays_hidden_for_a_profile_with_its_own_curve() {
    let (_temp, mut app, _ids, file) = setup();
    fs::write(&file, synthetic::with_curve("Test Camera")).unwrap();
    apply(&mut app, Profile::Camera, Some(&file)).unwrap();
    let h = harness(app, None);
    assert!(h.query_by_label("Clear profile").is_some());
    assert!(h.query_by_label("Camera tone").is_none());
    assert!(h.query_by_label("Preserve hue").is_none());
}

#[test]
fn registered_picker_works_after_original_is_removed() {
    for (preview, theme) in [(false, egui::Theme::Dark), (true, egui::Theme::Light)] {
        let (_temp, mut app, ids, file) = setup();
        apply(&mut app, Profile::Camera, Some(&file)).unwrap();
        fs::remove_file(file).unwrap();
        let profile = app.develop.working().profile;
        app.session.set_active(ids[1]);
        app.sync_working();
        app.status.clear();
        let mut h = harness(app, None);
        crate::v2::enable(&h.ctx, preview);
        h.ctx.set_theme(theme);
        h.set_size(egui::vec2(265., 540.));
        h.run();
        h.get_by_role(egui::accesskit::Role::ComboBox).click();
        // A background scan supplies the list. Use step() until the worker
        // has answered so its repaint can't trip Harness::run's frame limit.
        for _ in 0..600 {
            h.step();
            if h.query_by_label("Test Profile").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run();
        let choice = h.get_by_label("Test Profile").rect();
        h.hover_at(choice.center());
        h.run();
        h.get_by_label("Test Profile").click();
        h.run();
        assert_eq!(
            h.state().develop.working().profile,
            profile,
            "preview={preview} choice={choice:?} status={}",
            h.state().status
        );
        assert_eq!(h.state().develop.history.undo.len(), 1);
    }
}

#[test]
fn reimport_repairs_a_missing_copy_without_a_duplicate_edit() {
    let (temp, mut app, _ids, file) = setup();
    apply(&mut app, Profile::Camera, Some(&file)).unwrap();
    let profile = app.develop.working().profile;
    let Profile::Dcp(id) = profile else { panic!() };
    let copy = temp.path().join("dcp-profiles").join(format!("{id}.dcp"));
    fs::remove_file(&copy).unwrap();
    let before = app.develop.develop_history.clone();
    let mut h = harness(app, Some(file));
    assert_eq!(
        label(h.state(), &h.ctx, profile),
        "Local profile unavailable"
    );
    assert!(h.query_by_label("Camera tone").is_none());
    h.get_by_label(IMPORT).click();
    h.run();
    assert!(copy.is_file());
    assert!(h.query_by_label("Camera tone").is_some());
    assert_eq!(label(h.state(), &h.ctx, profile), "Test Profile");
    assert_eq!(h.state().develop.develop_history, before);
}

#[test]
fn cancel_or_wrong_camera_leaves_photo_and_history_untouched() {
    for pick in [false, true] {
        let (_temp, mut app, ids, file) = setup();
        app.session.set_active(ids[2]);
        app.sync_working();
        let before = app.develop.develop_history.clone();
        let mut h = harness(app, pick.then_some(file));
        h.get_by_label(IMPORT).click();
        h.run();
        assert_eq!(
            h.query_by_label("Choose a profile for this camera.")
                .is_some(),
            pick
        );
        assert_eq!(h.state().develop.develop_history, before);
        assert_eq!(h.state().develop.working().profile, Profile::Camera);
        assert!(h.state().develop.history.undo.is_empty());
    }
}

#[test]
fn relinked_camera_cannot_receive_a_profile_through_history_or_a_snapshot() {
    let (_temp, mut app, ids, file) = setup();
    apply(&mut app, Profile::Camera, Some(&file)).unwrap();
    let next = app.develop.working().profile;
    let entry = app.develop.develop_history[0].id;
    app.create_develop_snapshot(SnapshotSource::Current);
    let snapshot = app.develop.develop_snapshots[0].id;
    app.undo();
    let before = app.develop.develop_history.len();
    let raw = app.asset(ids[0]).unwrap().path.clone();
    fs::write(&raw, fixture(false, "Other Camera")).unwrap();
    app.redo();
    app.restore_history_entry(entry);
    app.restore_snapshot_entry(snapshot);
    assert_eq!(app.develop.working().profile, Profile::Camera);
    assert_eq!(app.develop.develop_history.len(), before);
    assert_eq!(app.status, ProfileError::WrongCamera.to_string());
    fs::write(&raw, fixture(false, "Test Camera")).unwrap();
    app.redo();
    assert_eq!(app.develop.working().profile, next);
}

#[test]
fn mixed_paste_skips_wrong_camera_and_v1_but_can_copy_sliders_alone() {
    let (_temp, mut app, ids, file) = setup();
    app.develop.working_mut().exposure = 1.;
    app.commit_edit();
    apply(&mut app, Profile::Camera, Some(&file)).unwrap();
    app.develop.working_mut().dcp_camera_tone = true;
    app.develop.working_mut().dcp_preserve_hue = true;
    app.commit_edit();
    let next = app.develop.working().clone();
    let mut h = harness(app, None);
    h.set_size(egui::vec2(600., 860.));
    h.run();
    for without_profile in [false, true] {
        let ctx = h.ctx.clone();
        transfer::run(h.state_mut(), &ctx, ids[0], true);
        h.run();
        if without_profile {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Color")
                .click();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Profile")
                .click();
            h.run();
        }
        let button = h
            .get_by_role_and_label(egui::accesskit::Role::Button, "Copy edits")
            .rect();
        h.hover_at(button.center());
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy edits")
            .click();
        h.run();
        assert!(
            !transfer::open(&ctx),
            "Copy dialog still open at {button:?}"
        );
        h.state_mut().session.select_all(&ids[1..]);
        transfer::run(h.state_mut(), &ctx, ids[1], false);
        let app = h.state();
        assert_eq!(app.asset(ids[1]).unwrap().develop, next, "{}", app.status);
        if !without_profile {
            assert!(app.status.contains("Skipped 2"), "{}", app.status);
        }
        for id in &ids[2..] {
            let saved = app.session.catalog.get(*id).unwrap().unwrap().develop;
            assert_eq!(saved.profile, Profile::Camera);
            assert!(!saved.dcp_camera_tone);
            assert!(!saved.dcp_preserve_hue);
            assert_eq!(saved.exposure, if without_profile { 1. } else { 0. });
            assert_eq!(
                saved.process_version,
                if *id == ids[3] {
                    ProcessVersion::V1
                } else {
                    ProcessVersion::V2
                }
            );
        }
    }
}
