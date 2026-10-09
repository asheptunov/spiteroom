//! AI preparation is optional: failures must not prevent ordinary rendering.
use std::path::PathBuf;

use rpe_ai::fdncnn::{denoise_tiled, Fdncnn};
use rpe_core::{AiPlate, DevelopSettings, WorkingImage};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum DenoiseStatus {
    #[default]
    Off,
    Pending,
    Applied,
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

/// Model and result belong to the worker's current source, never the edit buffer.
pub(super) struct DenoiseCache {
    path: Option<PathBuf>,
    supported: bool,
    model: Option<Fdncnn>,
    plate: Option<AiPlate>,
    failure: Option<DenoiseFailure>,
    pub status: DenoiseStatus,
}

impl Default for DenoiseCache {
    fn default() -> Self {
        Self::configured(
            std::env::var_os("RPE_AI_FDNCNN_MODEL").map(PathBuf::from),
            cfg!(target_os = "macos"),
        )
    }
}

impl DenoiseCache {
    pub fn configured(path: Option<PathBuf>, supported: bool) -> Self {
        Self {
            path,
            supported,
            model: None,
            plate: None,
            failure: None,
            status: DenoiseStatus::Off,
        }
    }

    pub fn prepare(
        &mut self,
        settings: &DevelopSettings,
        downsample: usize,
        head: &WorkingImage,
        mut cancelled: impl FnMut() -> bool,
    ) -> Option<AiPlate> {
        self.status = DenoiseStatus::Off;
        if !requested(settings) {
            return None;
        }
        if let Some(error) = &self.failure {
            self.status = DenoiseStatus::Unavailable(error.clone());
            return None;
        }
        let result = self.load_plate(downsample, head, &mut cancelled);
        match result {
            Ok(plate) => {
                self.status = if plate.is_some() {
                    DenoiseStatus::Applied
                } else {
                    DenoiseStatus::Pending
                };
                plate
            }
            Err(error) => {
                // Superseding an edit cancels inference; that is not a model
                // failure to retain for the next request on this photo.
                if cancelled() {
                    self.status = DenoiseStatus::Pending;
                    return None;
                }
                self.failure = Some(error.clone());
                self.status = DenoiseStatus::Unavailable(error);
                None
            }
        }
    }

    fn load_plate(
        &mut self,
        downsample: usize,
        head: &WorkingImage,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Option<AiPlate>, DenoiseFailure> {
        if !self.supported {
            return Err(DenoiseFailure::new(
                "AI denoise is unavailable in this build on this platform.",
                "This build uses a macOS-only Core ML denoiser. Turn off Denoise to continue with manual noise reduction.",
                false,
            ));
        }
        let path = self.path.as_ref().ok_or_else(|| DenoiseFailure::new(
            "The AI denoise model is not configured.",
            "Configure RPE_AI_FDNCNN_MODEL with a compiled Core ML model before launching this build, or turn off Denoise.",
            true,
        ))?;
        if downsample != 1 {
            return Ok(None);
        }
        if let Some(plate) = &self.plate {
            return Ok(Some(plate.clone()));
        }
        if self.model.is_none() {
            self.model = Some(Fdncnn::load(path).map_err(|error| {
                DenoiseFailure::new(
                    "The AI denoise model could not be loaded.",
                    format!(
                        "{}: {error}. Check the compiled model and choose Retry.",
                        path.display()
                    ),
                    true,
                )
            })?);
        }
        let pixels = denoise_tiled(
            self.model.as_mut().expect("model loaded"),
            head.camera_rgb(),
            head.width,
            head.height,
            25.0,
            cancelled,
        )
        .map_err(|error| {
            DenoiseFailure::new(
                "AI denoise processing failed.",
                format!("{error}. Choose Retry or turn off Denoise."),
                true,
            )
        })?;
        let quantized = pixels
            .into_iter()
            .map(|p| p.map(|c| (c.clamp(0.0, 1.0) * 65535.0).round() as u16))
            .collect();
        let plate = AiPlate::new(head.width, head.height, quantized).ok_or_else(|| {
            DenoiseFailure::new(
                "AI denoise produced an invalid image.",
                "Choose Retry or turn off Denoise.",
                true,
            )
        })?;
        self.plate = Some(plate.clone());
        Ok(Some(plate))
    }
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
        _ => false,
    }
}
