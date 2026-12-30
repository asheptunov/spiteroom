use super::*;
use crate::denoise_preview::{self, DenoiseStatus};
use crate::develop_preview::{queue_denoise, DenoiseAction};

/// A V2.0 edit keeps its own Amount. The saved default fits the newer blend.
pub(crate) fn turn_on(edit: &mut rpe_core::DevelopSettings, default: f32) {
    rpe_core::develop::set_ai_denoise(edit, true);
    if edit.ai_denoise.separate_chroma() || !edit.ai_denoise.requested() {
        edit.ai_denoise.set_amount(default);
    }
}

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui, fine: bool) -> (DenoiseStatus, bool) {
    let key = attempt(app);
    let denoise_status = control_status(app, ui.ctx(), key);
    let mut result = (denoise_status.clone(), false);
    let mut controls = |ui: &mut egui::Ui| {
        let default = app.settings_flow.settings.ai_denoise_amount.clamp(1., 100.);
        let mut enabled = app.develop.working().ai_denoise.enabled;
        let gate = crate::develop_preview::denoise_gate(app.preview_state.preview());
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
                if installed {
                    crate::v2::info(ui,"AI Denoise runs on this computer. Adjust Amount without running the model again.");
                } else {
                    crate::v2::info(
                        ui,
                        &format!(
                            "{} downloads a model ({} MB) on first use to reduce noise on this computer.",
                            crate::branding::APP_NAME,
                            bytes.div_ceil(1_000_000)
                        ),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui|{
                    crate::v2::switch(ui,&mut enabled,"Denoise")
                }).inner
            }).inner
        } else {
            crate::v2::toggle(ui, &mut enabled, "Denoise")
        };
        if response.changed() {
            if enabled {
                turn_on(w, default);
            } else {
                rpe_core::develop::set_ai_denoise(w, false);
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
                download_denoise = download;
                retry_denoise = !download;
            }
        }
        if download_denoise || retry_denoise {
            edited |= !w.ai_denoise.enabled || w.ai_denoise.amount == 0.;
            if !w.ai_denoise.requested() {
                turn_on(w, default);
            }
        }
        crate::denoise_gate::acceleration::controls(ui, &gate, &denoise_status);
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
            rpe_core::develop::set_ai_denoise(w, false);
            edited = true;
        }
        storage(app, ui, gate.plates.disk.usage());
        if save {
            save_default(app, selected);
        }
        if cancel_denoise || retry_denoise || download_denoise {
            ui.data_mut(|d| d.remove::<DenoiseStatus>(key));
        }
        if retry_denoise || download_denoise {
            queue_denoise(
                app,
                DenoiseAction::Retry(
                    download_denoise.then_some(crate::denoise_job::Download::Model),
                ),
            );
        }
        if cancel_denoise || (response.changed() && !enabled) {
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
        rpe_core::develop::set_ai_denoise(app.develop.working_mut(), false);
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

fn first_download(turned_on: bool, installed: bool) -> bool {
    turned_on && !installed
}

fn storage(app: &mut RpeApp, ui: &mut egui::Ui, usage: crate::denoise_reuse::disk::Usage) {
    if usage.low {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "Disk space is low. Free up space to save more denoise results.",
        );
    } else if usage.failed {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "Denoise storage is unavailable. Some photos may need to run again.",
        );
    }
    ui.collapsing("Denoise storage", |ui| {
        let size = |bytes: u64| {
            if bytes >= 1 << 30 {
                format!("{:.1} GiB", bytes as f64 / 1073741824.)
            } else {
                format!("{} MiB", bytes.div_ceil(1 << 20))
            }
        };
        ui.label(format!("Enabled · {}", size(usage.protected)));
        ui.label(format!("Unused · {}", size(usage.unused)));
        let previous = app.settings_flow.settings.denoise_unused_gib;
        let mut limit = previous;
        let limits = egui::ComboBox::from_label("Unused storage limit")
            .selected_text(format!("{limit} GiB"))
            .show_ui(ui, |ui| {
                for n in [0, 5, 10, 20, 50, 100] {
                    ui.selectable_value(&mut limit, n, format!("{n} GiB"));
                }
            });
        crate::v2::help(
            limits.response,
            "Remove the oldest unused results from all catalogs above this limit.",
        );
        if previous != limit {
            app.settings_flow.settings.denoise_unused_gib = limit;
            if let Err(e) = app.persist_settings() {
                app.settings_flow.settings.denoise_unused_gib = previous;
                app.status = format!("Could not save the denoise storage limit. {e}");
            }
        }
    });
}

#[cfg(test)]
#[path = "ui_denoise_controls_tests.rs"]
mod tests;
