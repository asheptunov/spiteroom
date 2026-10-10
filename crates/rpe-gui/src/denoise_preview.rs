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
    effective.ai_denoise.enabled = requested(settings) && *status == DenoiseStatus::Applied;
    effective
}

pub(crate) fn controls(ui: &mut egui::Ui, status: &DenoiseStatus) -> bool {
    if *status != DenoiseStatus::Off {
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
            error.retryable && ui.button("Retry denoise").clicked()
        }
        DenoiseStatus::Pending => {
            ui.small("AI denoise not applied yet; showing manual noise reduction.");
            false
        }
        DenoiseStatus::NeedsDownload => {
            ui.label("Download the AI denoise model (77 MB) to use Denoise.");
            ui.small("Photos stay on this computer. The model works offline after download.");
            false
        }
        DenoiseStatus::Downloading { downloaded, total } => {
            ui.add(
                egui::ProgressBar::new(*downloaded as f32 / *total as f32)
                    .text("Downloading denoise model"),
            );
            false
        }
        DenoiseStatus::Loading => {
            ui.label("Preparing denoise model; showing manual noise reduction.");
            false
        }
        DenoiseStatus::Processing {
            completed,
            total,
            provider,
        } => {
            ui.add(
                egui::ProgressBar::new(*completed as f32 / (*total).max(1) as f32)
                    .text(format!("Denoise: {completed}/{total} tiles ({provider})")),
            );
            false
        }
        DenoiseStatus::Canceled => {
            ui.label("Denoise canceled; showing manual noise reduction.");
            ui.button("Retry denoise").clicked()
        }
        _ => false,
    }
}
