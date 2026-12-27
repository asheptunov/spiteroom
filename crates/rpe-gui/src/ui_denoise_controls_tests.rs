use super::*;

#[test]
fn retry_matches_the_stage() {
    use crate::denoise_preview::DenoiseFailure;
    let failed = DenoiseStatus::Unavailable(DenoiseFailure::new("processing", "", true));
    let download = DenoiseStatus::Unavailable(DenoiseFailure::download("download", "", true));
    assert_eq!(action(&download, false), Some(("Retry download", true)));
    assert_eq!(action(&download, true), Some(("Retry download", true)));
    assert_eq!(action(&failed, true), Some(("Retry denoise", false)));
    assert_eq!(action(&DenoiseStatus::Canceled, true), None);
    assert_eq!(
        action(&DenoiseStatus::Canceled, false),
        Some(("Download", true))
    );
}

#[test]
fn only_an_explicit_enable_requests_a_missing_model() {
    assert!(first_download(true, false));
    assert!(!first_download(false, false));
    assert!(!first_download(true, true));
    assert!(!first_download(false, true));
}

#[test]
fn zero_ai_amount_can_be_raised_and_undone_without_toggling_denoise() {
    use crate::smoke_helpers::{app_in_develop, primary_clicks};
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};

    let error = denoise_preview::DenoiseFailure::new("processing", "", true);
    for (theme, failed) in [
        (egui::Theme::Light, DenoiseStatus::Canceled),
        (egui::Theme::Dark, DenoiseStatus::Unavailable(error)),
    ] {
        let (mut app, id) = app_in_develop();
        let w = app.develop.working_mut();
        w.ai_denoise.enabled = true;
        w.ai_denoise.amount = 0.;
        app.commit_edit();
        let saved = app.develop.working().clone();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let status = control_status(app, ui.ctx(), attempt(app));
                let ai = &mut app.develop.working_mut().ai_denoise;
                if amount_slider(ui, ai, true, &status, false, 30.) {
                    app.stage_working(DevelopAction::Auto);
                }
                app.record_history(ui.ctx());
            },
            app,
        );
        crate::v2::enable(&h.ctx, true);
        h.ctx.set_theme(theme);
        h.set_size(egui::vec2(285., 180.));
        h.run();
        let rail = h.get_by_role_and_label(Role::Slider, "AI Amount").rect();
        primary_clicks(&mut h, rail.center(), 1);
        assert!(h.state().develop.working().ai_denoise.requested());
        let key = attempt(h.state());
        // Simulate settle() before undo restores the saved zero-strength edit.
        h.ctx.data_mut(|d| d.insert_temp(key, failed.clone()));
        h.state_mut().develop.working_mut().ai_denoise.enabled = false;
        assert_eq!(control_status(h.state(), &h.ctx, key), failed);
        h.state_mut().undo();
        assert_eq!(control_status(h.state(), &h.ctx, key), DenoiseStatus::Off);
        assert_eq!(h.state().develop.working(), &saved);
        assert_eq!(
            h.state()
                .session
                .catalog
                .active_develop_version(id)
                .unwrap()
                .develop,
            saved
        );
        h.run();
        h.get_by_role_and_label(Role::Slider, "AI Amount").focus();
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert!(h.state().develop.working().ai_denoise.requested());
    }
}

#[test]
fn denoise_default_is_personal_and_keyboard_accessible() {
    use crate::smoke_helpers::app_in_develop;
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};
    for gallery in [false, true] {
        let (mut app, _) = app_in_develop();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        app.settings_flow.settings_path = Some(path.clone());
        let edit = app.develop.working_mut();
        rpe_core::develop::set_ai_denoise(edit, true);
        edit.ai_denoise.set_amount(45.);
        let saved = edit.clone();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let default = app.settings_flow.settings.ai_denoise_amount;
                let amount = app.develop.working().ai_denoise.amount;
                if default_action(ui, default, amount) {
                    save_default(app, amount);
                }
            },
            app,
        );
        crate::v2::enable(&h.ctx, gallery);
        h.set_size(egui::vec2(285., 140.));
        h.run();
        h.get_by_role_and_label(Role::Button, "Set as default")
            .focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(
            crate::settings::Settings::load_from(&path).ai_denoise_amount,
            45.
        );
        assert_eq!(h.state().develop.working(), &saved);
    }
}

#[test]
fn denoise_manual_fallback_uses_the_pre_ai_strengths() {
    let mut settings = DevelopSettings {
        color_nr: 39.,
        luma_nr: 11.,
        ..Default::default()
    };
    rpe_core::develop::set_ai_denoise(&mut settings, true);
    let fallback = denoise_preview::render_settings(&settings, &DenoiseStatus::Pending);
    assert_eq!((fallback.color_nr, fallback.luma_nr), (39., 11.));
    assert_eq!((settings.color_nr, settings.luma_nr), (0., 0.));
}

#[test]
fn a_v2_0_edit_keeps_its_own_amount_when_denoise_is_switched_on() {
    let mut edit = rpe_core::DevelopSettings::default();
    edit.upgrade_process();
    let mut old = edit.clone();
    old.v2_minor = rpe_core::V2Minor::V2_0;
    old.ai_denoise.amount = 65.;
    turn_on(&mut old, 30.);
    assert_eq!(old.ai_denoise.amount, 65.);
    old.ai_denoise.amount = 0.;
    turn_on(&mut old, 30.);
    assert!(old.ai_denoise.requested());
    turn_on(&mut edit, 35.);
    assert_eq!(edit.ai_denoise.amount, 35.);
}

#[test]
fn denoise_storage_separates_enabled_and_unused_results() {
    use egui_kittest::{kittest::Queryable, Harness};
    for gallery in [false, true] {
        let (app, _) = crate::smoke_helpers::app_in_develop();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                storage(
                    app,
                    ui,
                    crate::denoise_reuse::disk::Usage {
                        protected: 1 << 30,
                        unused: 2 << 20,
                        low: true,
                        failed: false,
                    },
                );
            },
            app,
        );
        crate::v2::enable(&h.ctx, gallery);
        h.run();
        h.get_by_label("Disk space is low. Free up space to save more denoise results.");
        h.get_by_label("Denoise storage").click();
        h.run();
        h.get_by_label("Enabled · 1.0 GiB");
        h.get_by_label("Unused · 2 MiB");
        assert_eq!(h.state().settings_flow.settings.denoise_unused_gib, 20);
    }
}
