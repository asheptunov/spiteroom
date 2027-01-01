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
    pub download: Option<crate::denoise_job::Download>,
}

impl DenoiseFailure {
    pub fn download(reason: &str, details: impl Into<String>, retryable: bool) -> Self {
        Self {
            download: Some(crate::denoise_job::Download::Model),
            ..Self::new(reason, details, retryable)
        }
    }
    pub fn new(reason: &str, details: impl Into<String>, retryable: bool) -> Self {
        Self {
            reason: reason.into(),
            details: details.into(),
            retryable,
            download: None,
        }
    }
}

pub(crate) fn requested(settings: &DevelopSettings) -> bool {
    settings.ai_denoise.requested()
}

/// Rendering without an applied plate must match the ordinary manual pipeline.
pub(super) fn render_settings(
    settings: &DevelopSettings,
    status: &DenoiseStatus,
) -> DevelopSettings {
    let mut effective = settings.clone();
    // The model has its own reconstruction choice. Leave the manual
    // toggle untouched in the saved edit and show an ordinary fallback.
    effective.edge_demosaic &= !requested(settings);
    if !requested(settings) || *status != DenoiseStatus::Applied {
        rpe_core::develop::set_ai_denoise(&mut effective, false);
    }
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

pub(crate) fn progress(ui: &mut egui::Ui, completed: u64, total: u64, unit: &str, scale: f64) {
    let key = ui.id().with(("denoise", unit, total));
    let now = ui.input(|i| i.time);
    let eta = ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Estimate>(key)
            .update(now, completed, total)
    });
    ui.label(if unit == "%" {
        let percent = completed as f64 * 100. / total.max(1) as f64;
        format!("{percent:.0}%{eta}")
    } else {
        format!(
            "{:.0} / {:.0} {unit}{eta}",
            completed as f64 / scale,
            total as f64 / scale
        )
    });
    ui.add(egui::ProgressBar::new(completed as f32 / total.max(1) as f32).desired_height(5.));
}
pub(crate) fn controls(ui: &mut egui::Ui, status: &DenoiseStatus) {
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
            ui.colored_label(
                ui.visuals().warn_fg_color,
                if error.download.is_some() {
                    "Download failed"
                } else {
                    "AI denoise not applied"
                },
            );
            ui.label(&error.reason);
            crate::v2::note(ui, "Showing image with manual noise reduction.");
            ui.collapsing("Denoise details", |ui| {
                ui.label(&error.details);
            });
        }
        DenoiseStatus::Pending => {
            crate::v2::note(ui, "Preparing AI denoise.");
        }
        DenoiseStatus::NeedsDownload => {
            let size =
                (rpe_ai::denoise::GRAPH.bytes + rpe_ai::denoise::WEIGHTS.bytes).div_ceil(1_000_000);
            ui.label(format!(
                "Download up to {size} MB to use AI noise reduction."
            ));
        }
        DenoiseStatus::Downloading { downloaded, total } if *total > 0 => {
            progress(ui, *downloaded, *total, "MB", 1_000_000.);
        }
        DenoiseStatus::Downloading { .. } => {
            ui.weak("Downloading…");
        }
        DenoiseStatus::Loading => {
            ui.label("Preparing the denoise model.");
        }
        DenoiseStatus::Processing {
            completed,
            total,
            provider: _,
        } if *total > 0 => {
            progress(ui, *completed as u64, *total as u64, "tiles", 1.);
        }
        DenoiseStatus::Processing { .. } => {
            ui.weak("Denoising…");
        }
        _ => {}
    }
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

#[test]
fn denoise_model_progress_handles_known_and_unknown_totals() {
    use egui_kittest::{kittest::Queryable, Harness};
    let h = Harness::new_ui(|ui| {
        controls(
            ui,
            &DenoiseStatus::Downloading {
                downloaded: 25_000_000,
                total: 100_000_000,
            },
        );
        controls(
            ui,
            &DenoiseStatus::Downloading {
                downloaded: 25_000_000,
                total: 0,
            },
        );
    });
    h.get_by_label("25 / 100 MB");
    h.get_by_label("Downloading…");
}
