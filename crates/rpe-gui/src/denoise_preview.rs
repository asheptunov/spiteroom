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

#[derive(Clone, Default)]
struct Estimate {
    start: Option<(f64, u64)>,
    last: u64,
    sampled: f64,
    text: String,
}

impl Estimate {
    fn update(&mut self, now: f64, done: u64, total: u64) -> String {
        if done < self.last || done >= total {
            *self = Self::default();
        }
        if done >= total {
            return String::new();
        }
        let (time, first) = *self.start.get_or_insert((now, done));
        self.last = done;
        let elapsed = now - time;
        if elapsed >= 4. && done > first && now - self.sampled >= 1. {
            self.sampled = now;
            let remaining = (elapsed * (total - done) as f64 / (done - first) as f64)
                .round()
                .max(1.);
            let (value, unit) = if remaining >= 3600. {
                (remaining / 3600., "hr")
            } else if remaining >= 60. {
                (remaining / 60., "min")
            } else {
                (remaining, "sec")
            };
            self.text = format!(" · about {value:.0} {unit} left");
        }
        self.text.clone()
    }
}

fn progress(ui: &mut egui::Ui, completed: u64, total: u64, unit: &str, scale: f64) {
    let key = ui.id().with(("denoise", unit, total));
    let now = ui.input(|i| i.time);
    let eta = ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Estimate>(key)
            .update(now, completed, total)
    });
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
            ui.small("Your photos stay on this computer. The model works offline after download.");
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

#[test]
fn estimate_throttles_and_clears_on_restart() {
    let mut t = Estimate::default();
    assert!(t.update(0., 0, 1000).is_empty());
    let first = t.update(4., 1, 1000);
    assert!(first.contains("1 hr"));
    assert_eq!(first, t.update(4.9, 10, 1000));
    assert!(t.update(5., 10, 1000).contains("min"));
    assert!(t.update(6., 500, 1000).contains("6 sec"));
    assert!(t.update(7., 0, 1000).is_empty());
    assert!(t.update(13., 1000, 1000).is_empty());
}
