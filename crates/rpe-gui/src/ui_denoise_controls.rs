use super::*;
use crate::denoise_preview::{self, DenoiseStatus};
use crate::develop_preview::{queue_denoise, DenoiseAction};

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui, fine: bool) -> (DenoiseStatus, bool) {
    let key = attempt(app);
    let denoise_status = control_status(app, ui.ctx(), key);
    let mut result = (denoise_status.clone(), false);
    let mut controls = |ui: &mut egui::Ui| {
        let default = app.settings_flow.settings.ai_denoise_amount.clamp(1., 100.);
        let mut enabled = app.develop.working().ai_denoise.enabled;
        let w = app.develop.working_mut();
        let mut edited = false;
        ui.separator();
        if !crate::v2::enabled(ui.ctx()) {
            ui.label("Detail");
        }

        let gallery = crate::v2::enabled(ui.ctx());
        let installed =
            !gallery || rpe_ai::denoise_store::present(&crate::app_paths::denoise_models_dir());

        let response = if gallery {
            let bytes = rpe_ai::denoise::GRAPH.bytes + rpe_ai::denoise::WEIGHTS.bytes;
            ui.horizontal(|ui|{
                ui.label("Denoise");
                crate::v2::info(ui,&format!("Spiteroom downloads a model ({} MB) on first use to reduce noise on this computer.", bytes.div_ceil(1_000_000)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui|{
                    crate::v2::switch(ui,&mut enabled,"Denoise")
                }).inner
            }).inner
        } else {
            crate::v2::toggle(ui, &mut enabled, "Denoise")
        };
        if response.changed() {
            w.set_ai_denoise(enabled);
            if enabled {
                w.ai_denoise.set_amount(default);
            }
        }
        edited |= response.changed();
        let mut retry_denoise = response.changed() && w.ai_denoise.enabled;

        edited |= amount_slider(
            ui,
            &mut w.ai_denoise,
            installed,
            &denoise_status,
            fine,
            default,
        );
        let selected = w.ai_denoise.amount;
        let save = w.ai_denoise.requested() && default_action(ui, default, selected);
        let denoise_status = if !edited && matches!(denoise_status, DenoiseStatus::Unavailable(_)) {
            denoise_status.clone()
        } else if !denoise_preview::requested(w) {
            if installed {
                DenoiseStatus::Off
            } else {
                DenoiseStatus::NeedsDownload
            }
        } else if edited {
            DenoiseStatus::Pending
        } else {
            denoise_status.clone()
        };
        if !gallery || matches!(denoise_status, DenoiseStatus::Unavailable(_)) {
            denoise_preview::controls(ui, &denoise_status);
        }
        let mut download_denoise = first_download(retry_denoise, installed);
        let mut acceleration = false;
        if let Some((caption, download)) =
            action(&denoise_status, installed).filter(|(label, _)| !gallery || *label != "Download")
        {
            use crate::v2::actions::{action, Symbol};
            if action(
                ui,
                caption,
                if caption == "Download" {
                    Symbol::Download
                } else {
                    Symbol::Retry
                },
            )
            .clicked()
            {
                acceleration = matches!(&denoise_status, DenoiseStatus::Unavailable(e) if e.download==Some(crate::denoise_job::Download::Acceleration));
                download_denoise = download;
                retry_denoise = !download;
            }
        }
        if download_denoise || retry_denoise {
            edited |= !w.ai_denoise.enabled || w.ai_denoise.amount == 0.;
            if !w.ai_denoise.requested() {
                w.set_ai_denoise(true);
                w.ai_denoise.set_amount(default);
            }
        }
        if installed {
            acceleration |= denoise_preview::acceleration_download(ui, &denoise_status);
        }
        download_denoise |= acceleration;
        let cancel_denoise = !gallery
            && denoise_preview::running(&denoise_status)
            && ui
                .button(
                    if matches!(denoise_status, DenoiseStatus::Downloading { .. }) {
                        "Cancel download"
                    } else {
                        "Cancel denoise"
                    },
                )
                .clicked();
        if cancel_denoise {
            w.set_ai_denoise(false);
            edited = true;
        }
        if save {
            save_default(app, selected);
        }
        if cancel_denoise || retry_denoise || download_denoise {
            ui.data_mut(|d| d.remove::<DenoiseStatus>(key));
        }
        if retry_denoise || download_denoise {
            queue_denoise(
                app,
                DenoiseAction::Retry(if acceleration {
                    Some(crate::denoise_job::Download::Acceleration)
                } else {
                    download_denoise.then_some(crate::denoise_job::Download::Model)
                }),
            );
        }
        if cancel_denoise {
            queue_denoise(app, DenoiseAction::Cancel);
        }

        result = (denoise_status, edited);
    };
    if crate::v2::enabled(ui.ctx()) {
        crate::v2::section(ui, "AI noise reduction", true, controls)
    } else {
        controls(ui)
    }
    result
}

fn default_action(ui: &mut egui::Ui, default: f32, amount: f32) -> bool {
    ui.horizontal(|ui| {
        ui.label(format!("Default amount {default:.0}"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(amount.round() != default, |ui| {
                crate::v2::actions::action(ui, "Set as default", crate::v2::actions::Symbol::Star)
                    .on_hover_text("Start new AI denoise edits at the current amount.")
                    .clicked()
            })
            .inner
        })
        .inner
    })
    .inner
}

fn save_default(app: &mut RpeApp, amount: f32) {
    let previous = app.settings_flow.settings.ai_denoise_amount;
    app.settings_flow.settings.ai_denoise_amount = amount.round().clamp(1., 100.);
    if let Err(e) = app.persist_settings() {
        app.settings_flow.settings.ai_denoise_amount = previous;
        app.status = format!("Could not save the default denoise amount. {e}");
    }
}

fn control_status(app: &RpeApp, ctx: &egui::Context, key: egui::Id) -> DenoiseStatus {
    let current = status(app);
    // A failed attempt switches Denoise off. Undo can restore an enabled
    // zero-strength edit on this version, which also reports Off.
    if crate::v2::enabled(ctx)
        && current == DenoiseStatus::Off
        && !app.develop.working().ai_denoise.enabled
    {
        ctx.data(|d| d.get_temp::<DenoiseStatus>(key))
            .unwrap_or_default()
    } else {
        current
    }
}

fn amount_slider(
    ui: &mut egui::Ui,
    ai: &mut rpe_core::develop::AiDenoise,
    installed: bool,
    status: &DenoiseStatus,
    fine: bool,
    default: f32,
) -> bool {
    let min = if ai.separate_chroma() { 1. } else { 0. };
    // Zero uses manual filtering, so there is no Applied status to wait for.
    let ready =
        *status == DenoiseStatus::Applied || (*status == DenoiseStatus::Off && ai.amount == 0.);
    ui.add_enabled_ui(
        !crate::v2::enabled(ui.ctx()) || (installed && ai.enabled && ready),
        |ui| noise_tuning_slider(ui, "AI Amount", &mut ai.amount, default, fine, min),
    )
    .inner
}

fn attempt(app: &RpeApp) -> egui::Id {
    egui::Id::new((
        "denoise failure",
        app.develop
            .working_id
            .and_then(|id| app.asset(id))
            .map(|asset| (&asset.path, asset.frame_index)),
        app.session.catalog.path(),
        app.develop.working_id,
        app.develop.working_version,
    ))
}
pub(crate) fn status(app: &RpeApp) -> DenoiseStatus {
    app.develop
        .working_id
        .and_then(|id| {
            app.asset(id).map(|asset| {
                app.preview_state.preview().denoise_status_for(
                    id,
                    app.develop.working_version.unwrap_or(-1),
                    &asset.path,
                    asset.frame_index,
                    app.session.catalog.path(),
                    app.develop.working(),
                )
            })
        })
        .unwrap_or_default()
}

// Settle even when Detail has closed. Only the current version and exact
// preview recipe can supply a terminal status. Keep the reason for retry.
pub(crate) fn settle(app: &mut RpeApp, ctx: &egui::Context) {
    if !denoise_preview::requested(app.develop.working()) {
        return;
    }
    let status = status(app);
    if matches!(
        status,
        DenoiseStatus::Canceled | DenoiseStatus::Unavailable(_)
    ) {
        ctx.data_mut(|d| d.insert_temp(attempt(app), status));
        if app.develop.history.run.is_some() {
            app.commit_edit();
        }
        app.develop.working_mut().set_ai_denoise(false);
        app.stage_working(DevelopAction::Auto);
        ctx.request_repaint();
    }
}
fn action(status: &DenoiseStatus, installed: bool) -> Option<(&'static str, bool)> {
    match status {
        DenoiseStatus::NeedsDownload => Some(("Download", true)),
        DenoiseStatus::Canceled if !installed => Some(("Download", true)),
        DenoiseStatus::Unavailable(e) if e.download.is_some() || !installed => {
            Some(("Retry download", true))
        }
        DenoiseStatus::Unavailable(e) if e.retryable => Some(("Retry denoise", false)),
        _ => None,
    }
}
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

fn first_download(turned_on: bool, installed: bool) -> bool {
    turned_on && !installed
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
        edit.set_ai_denoise(true);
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
    settings.set_ai_denoise(true);
    let fallback = denoise_preview::render_settings(&settings, &DenoiseStatus::Pending);
    assert_eq!((fallback.color_nr, fallback.luma_nr), (39., 11.));
    assert_eq!((settings.color_nr, settings.luma_nr), (0., 0.));
}
