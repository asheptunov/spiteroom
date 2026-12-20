//! AI preparation is optional: failures must not prevent ordinary rendering.

use rpe_core::DevelopSettings;

pub(super) use crate::denoise_job::DenoiseCache;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum DenoiseStatus {
    #[default]
    Off,
    Pending,
    Applied,
    NeedsDownload,
    Downloading {
        downloaded: u64,
        total: u64,
    },
    Loading,
    Processing {
        completed: usize,
        total: usize,
        provider: String,
    },
    Canceled,
    Unavailable(DenoiseFailure),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DenoiseFailure {
    pub reason: String,
    pub details: String,
    pub retryable: bool,
}

impl DenoiseFailure {
    pub fn new(reason: &str, details: impl Into<String>, retryable: bool) -> Self {
        Self {
            reason: reason.into(),
            details: details.into(),
            retryable,
        }
    }
}

pub(crate) fn requested(settings: &DevelopSettings) -> bool {
    settings.ai_denoise.enabled && settings.ai_denoise.amount > 0.0
}

/// Rendering without an applied plate must match the ordinary manual pipeline.
pub(super) fn render_settings(
    settings: &DevelopSettings,
    status: &DenoiseStatus,
) -> DevelopSettings {
    let mut effective = settings.clone();
    // AI always starts from the standard mosaic, including while its
    // model is loading or its plate is unavailable.
    effective.edge_demosaic &= !requested(settings);
    effective.ai_denoise.enabled = requested(settings) && *status == DenoiseStatus::Applied;
    effective
}

fn progress(ui: &mut egui::Ui, completed: u64, total: u64, unit: &str, scale: f64) {
    let key = ui.id().with(("denoise", unit, total));
    let now = ui.input(|i| i.time);
    let (first, time, _) = ui.data_mut(|d| {
        let p = d.get_temp_mut_or_insert_with(key, || (completed, now, completed));
        if p.2 > completed {
            *p = (completed, now, completed);
        }
        p.2 = completed;
        *p
    });
    let elapsed = now - time;
    let eta = if elapsed > 4. && completed > first {
        format!(
            " · about {:.0}s left",
            elapsed * total.saturating_sub(completed) as f64 / (completed - first) as f64
        )
    } else {
        String::new()
    };
    ui.label(format!(
        "{:.0} / {:.0} {unit}{eta}",
        completed as f64 / scale,
        total as f64 / scale
    ));
    ui.add(egui::ProgressBar::new(completed as f32 / total.max(1) as f32).desired_height(5.));
}
pub(crate) fn controls(ui: &mut egui::Ui, status: &DenoiseStatus) -> bool {
    if !crate::v2::enabled(ui.ctx()) && *status != DenoiseStatus::Off {
        ui.collapsing("Denoise model information", |ui| {
            ui.label(
                "SCUNet real-photo PSNR model, by Kai Zhang and contributors. Apache License 2.0.",
            );
            ui.hyperlink_to(
                "Model source and provenance",
                "https://huggingface.co/Heliosoph/scunet-onnx",
            );
            ui.collapsing("Model license", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        ui.label(include_str!(
                            "../../../assets/licenses/SCUNet-Apache-2.0.txt"
                        ));
                    });
            });
        });
    }
    match status {
        DenoiseStatus::Unavailable(error) => {
            ui.colored_label(egui::Color32::YELLOW, "AI denoise not applied");
            ui.label(&error.reason);
            ui.small("Showing image with manual noise reduction.");
            ui.collapsing("Denoise details", |ui| {
                ui.label(&error.details);
            });
            error.retryable
                && if crate::v2::enabled(ui.ctx()) {
                    crate::v2::icon(ui, "Retry denoise", "retry").clicked()
                } else {
                    ui.button("Retry denoise").clicked()
                }
        }
        DenoiseStatus::Pending => {
            ui.small("AI denoise not applied yet; showing manual noise reduction.");
            false
        }
        DenoiseStatus::NeedsDownload => {
            let size = rpe_ai::denoise_store::download_bytes().div_ceil(1_000_000);
            ui.label(format!(
                "Download up to {size} MB to use AI noise reduction."
            ));
            ui.small("Photos stay on this computer. The model works offline after download.");
            if rpe_ai::rtx_store::eligible() {
                ui.small(
                    "Includes NVIDIA acceleration. Downloading accepts the NVIDIA runtime terms.",
                );
                ui.hyperlink_to(
                    "NVIDIA runtime terms",
                    "https://docs.nvidia.com/deeplearning/tensorrt-rtx/latest/reference/sla.html",
                );
            }
            false
        }
        DenoiseStatus::Downloading { downloaded, total } => {
            progress(ui, *downloaded, *total, "MB", 1_000_000.);
            false
        }
        DenoiseStatus::Loading => {
            ui.label("Preparing denoise model; showing manual noise reduction.");
            false
        }
        DenoiseStatus::Processing {
            completed,
            total,
            provider: _,
        } => {
            progress(ui, *completed as u64, *total as u64, "tiles", 1.);
            false
        }
        DenoiseStatus::Canceled => {
            ui.label("Denoise canceled; showing manual noise reduction.");
            if crate::v2::enabled(ui.ctx()) {
                crate::v2::icon(ui, "Retry denoise", "retry").clicked()
            } else {
                ui.button("Retry denoise").clicked()
            }
        }
        _ => false,
    }
}

pub(crate) fn acceleration_download(ui: &mut egui::Ui, denoise_status: &DenoiseStatus) -> bool {
    if rpe_ai::rtx_store::eligible()
        && !rpe_ai::rtx_store::present(&rpe_ai::denoise_store::models_dir())
        && !matches!(
            denoise_status,
            DenoiseStatus::NeedsDownload | DenoiseStatus::Downloading { .. }
        )
    {
        ui.small("Faster NVIDIA denoise needs a one-time runtime download (120 MB). Existing denoise remains available.");
        ui.hyperlink_to(
            "NVIDIA runtime terms",
            "https://docs.nvidia.com/deeplearning/tensorrt-rtx/latest/reference/sla.html",
        );
        return ui
            .button("Agree and download NVIDIA acceleration")
            .clicked();
    }
    false
}

pub(crate) fn running(status: &DenoiseStatus) -> bool {
    matches!(
        status,
        DenoiseStatus::Downloading { .. }
            | DenoiseStatus::Loading
            | DenoiseStatus::Processing { .. }
    )
}

#[cfg(test)]
#[test]
fn cancellation_is_only_available_for_work_in_progress() {
    assert!(!running(&DenoiseStatus::NeedsDownload));
    assert!(!running(&DenoiseStatus::Pending));
    assert!(!running(&DenoiseStatus::Applied));
    assert!(running(&DenoiseStatus::Loading));
    assert!(running(&DenoiseStatus::Downloading {
        downloaded: 1,
        total: 4
    }));
}
