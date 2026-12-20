use super::*;
use crate::denoise_preview::{self, DenoiseStatus};

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui, fine: bool) -> (DenoiseStatus, bool) {
    let mut denoise_status = status(app);
    let key = attempt(app);
    if crate::v2::enabled(ui.ctx()) && denoise_status == DenoiseStatus::Off {
        denoise_status = ui
            .data(|d| d.get_temp::<DenoiseStatus>(key))
            .unwrap_or_default();
    }
    let mut result = (denoise_status.clone(), false);
    let mut controls = |ui: &mut egui::Ui| {
        let d = DevelopSettings::default();
        let w = app.develop.working_mut();
        let mut edited = false;
        ui.separator();
        if !crate::v2::enabled(ui.ctx()) {
            ui.label("Detail");
        }

        let gallery = crate::v2::enabled(ui.ctx());
        let installed =
            !gallery || rpe_ai::denoise_store::present(&rpe_ai::denoise_store::models_dir());

        let mut retry_denoise = false;
        ui.add_enabled_ui(installed || w.ai_denoise.enabled, |ui| {
            let response = crate::v2::toggle(ui, &mut w.ai_denoise.enabled, "Denoise");
            edited |= response.changed();
            retry_denoise = response.changed() && w.ai_denoise.enabled;
            if retry_denoise && w.ai_denoise.amount == 0. {
                w.ai_denoise.amount = d.ai_denoise.amount;
            }
        });
        ui.add_enabled_ui(
            !gallery
                || installed && w.ai_denoise.enabled && denoise_status == DenoiseStatus::Applied,
            |ui| {
                edited |= slider(
                    ui,
                    "AI Amount",
                    &mut w.ai_denoise.amount,
                    0.0..=100.0,
                    d.ai_denoise.amount,
                    fine,
                );
            },
        );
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
        denoise_preview::controls(ui, &denoise_status);
        let mut download_denoise = false;
        if let Some((caption, download)) = action(&denoise_status, installed) {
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
            w.ai_denoise.enabled = true;
            if w.ai_denoise.amount == 0. {
                w.ai_denoise.amount = d.ai_denoise.amount.max(1.);
            }
        }
        if installed {
            download_denoise |= denoise_preview::acceleration_download(ui, &denoise_status);
        }
        let cancel_denoise = denoise_preview::running(&denoise_status)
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
            w.ai_denoise.enabled = false;
            edited = true;
        }
        if cancel_denoise || retry_denoise || download_denoise {
            ui.data_mut(|d| d.remove::<DenoiseStatus>(key));
        }
        if retry_denoise || download_denoise {
            app.preview_state
                .preview_mut()
                .retry_denoise(download_denoise);
        }
        if cancel_denoise {
            app.preview_state.preview_mut().cancel_denoise();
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

fn attempt(app: &RpeApp) -> egui::Id {
    egui::Id::new((
        "denoise failure",
        app.session.catalog.path(),
        app.develop.working_id,
        app.develop.working_version,
    ))
}
fn status(app: &RpeApp) -> DenoiseStatus {
    app.develop
        .working_id
        .and_then(|id| {
            app.asset(id).map(|asset| {
                app.preview_state.preview().denoise_status_for(
                    id,
                    app.develop.working_version.unwrap_or(-1),
                    &asset.path,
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
        app.develop.working_mut().ai_denoise.enabled = false;
        app.stage_working(DevelopAction::Auto);
        ctx.request_repaint();
    }
}
fn action(status: &DenoiseStatus, installed: bool) -> Option<(&'static str, bool)> {
    match status {
        DenoiseStatus::NeedsDownload => Some(("Download", true)),
        DenoiseStatus::Canceled if !installed => Some(("Download", true)),
        DenoiseStatus::Unavailable(e) if e.download || !installed => Some(("Retry download", true)),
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
