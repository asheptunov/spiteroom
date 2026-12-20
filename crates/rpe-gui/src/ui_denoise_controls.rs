use super::*;
use crate::denoise_preview::{self, DenoiseStatus};

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui, fine: bool) -> (DenoiseStatus, bool) {
    let denoise_status = app
        .develop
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
        .unwrap_or_default();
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
        let denoise_status = if !denoise_preview::requested(w) {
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
        retry_denoise |= denoise_preview::controls(ui, &denoise_status);
        let mut download_denoise = matches!(denoise_status, DenoiseStatus::NeedsDownload)
            || !installed
                && matches!(
                    denoise_status,
                    DenoiseStatus::Unavailable(_) | DenoiseStatus::Canceled
                );
        if download_denoise {
            download_denoise = if gallery {
                ui.horizontal(|ui| {
                    let icon = crate::v2::icon(ui, "Download AI denoise", "download");
                    let label = ui.add(egui::Label::new("Download").sense(egui::Sense::click()));
                    icon.clicked() || label.clicked()
                })
                .inner
            } else {
                ui.button("Download denoise model").clicked()
            };
        }
        if download_denoise {
            edited |= !w.ai_denoise.enabled || w.ai_denoise.amount == 0.;
            w.ai_denoise.enabled = true;
            if w.ai_denoise.amount == 0. {
                w.ai_denoise.amount = d.ai_denoise.amount.max(1.);
            }
        }
        if installed {
            download_denoise |= denoise_preview::acceleration_download(ui, &denoise_status);
        }
        let cancel_denoise =
            denoise_preview::running(&denoise_status) && ui.button("Cancel denoise").clicked();
        if retry_denoise {
            app.preview_state.preview_mut().retry_denoise();
        }
        if download_denoise {
            app.preview_state.preview_mut().download_denoise();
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
