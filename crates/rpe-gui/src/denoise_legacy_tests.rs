use crate::denoise_preview::{requested, DenoiseFailure, DenoiseStatus};
use rpe_ai::fdncnn::{denoise_tiled, Fdncnn};
use rpe_core::{AiPlate, DevelopSettings, WorkingImage};
use std::path::PathBuf;
/// Model and result belong to the worker's current source, never the edit buffer.
pub(super) struct LegacyCache {
    path: Option<PathBuf>,
    supported: bool,
    model: Option<Fdncnn>,
    plate: Option<AiPlate>,
    failure: Option<DenoiseFailure>,
    pub status: DenoiseStatus,
}

impl Default for LegacyCache {
    fn default() -> Self {
        Self::configured(
            std::env::var_os("RPE_AI_FDNCNN_MODEL").map(PathBuf::from),
            cfg!(target_os = "macos"),
        )
    }
}

impl LegacyCache {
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
