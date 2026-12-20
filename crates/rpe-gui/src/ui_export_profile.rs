//! One explicit output choice per export batch. Never inherit a monitor transform.
#[cfg(test)]
#[path = "ui_export_profile_tests.rs"]
mod tests;

use crate::ui_screen::{intent_picker, load, profile_error, Named};
use egui::{Context, Ui};
use rpe_icc::{Intent, Transform};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
};

#[derive(Clone)]
pub(crate) struct Output {
    profile: Arc<Named>,
    perceptual: bool,
    transform: Transform,
}

impl Output {
    pub(crate) fn prepare(profile: Arc<Named>, perceptual: bool) -> Result<Self, String> {
        let intent = if perceptual {
            Intent::Perceptual
        } else {
            Intent::RelativeColorimetric
        };
        let transform = Transform::output(&profile.profile, intent).map_err(profile_error)?;
        Ok(Self {
            profile,
            perceptual,
            transform,
        })
    }

    pub(crate) fn convert(&self, src: &[f32], dst: &mut [f32]) -> rpe_core::Result<()> {
        self.transform
            .apply(src, dst)
            .map_err(|e| rpe_core::CoreError::OutputColor(e.to_string()))
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.profile.bytes.clone()
    }
}

#[derive(Default)]
pub(crate) struct Selection {
    pub(crate) selected: Option<Output>,
    pending: Option<mpsc::Receiver<Result<Output, String>>>,
    error: Option<String>,
}

impl Selection {
    pub(crate) fn ready(&self) -> bool {
        self.pending.is_none() && self.error.is_none()
    }

    fn request(
        &mut self,
        ctx: &Context,
        prepare: impl FnOnce() -> Result<Output, String> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.error = None;
        let wake = ctx.clone();
        std::thread::spawn(move || {
            if tx.send(prepare()).is_ok() {
                wake.request_repaint();
            }
        });
        ctx.request_repaint();
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(rx) = &self.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(80));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err("Couldn’t prepare this profile.".into()),
        };
        self.pending = None;
        match result {
            Ok(output) => self.selected = Some(output),
            Err(message) => self.error = Some(message),
        }
    }

    pub(crate) fn controls(
        &mut self,
        ui: &mut Ui,
        proof: Option<(Arc<Named>, bool)>,
        picker: impl Fn() -> Option<PathBuf>,
    ) {
        self.poll(ui.ctx());
        let help =
            "Convert colors for this export and embed the selected RGB profile in each JPEG.";
        let current = self
            .selected
            .as_ref()
            .map_or("sRGB", |o| o.profile.label.as_str());
        ui.horizontal(|ui| {
            ui.label("Output profile").on_hover_text(help);
            ui.add(egui::Label::new(current).truncate())
                .on_hover_text(current);
        });
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Preparing profile…");
            });
            return;
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            if ui.button("Keep current profile").clicked() {
                self.error = None;
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose profile…").on_hover_text(help).clicked() {
                if let Some(path) = picker() {
                    let intent = self.selected.as_ref().is_some_and(|o| o.perceptual);
                    self.request(ui.ctx(), move || Output::prepare(load(path)?, intent));
                }
            }
            if let Some((profile, intent)) = proof {
                if ui
                    .button("Use proof profile")
                    .on_hover_text("Use the profile and intent selected for soft proofing.")
                    .clicked()
                {
                    self.request(ui.ctx(), move || Output::prepare(profile, intent));
                }
            }
            if self.selected.is_some() && ui.button("Use sRGB").clicked() {
                *self = Self::default();
            }
        });
        if let Some(output) = &self.selected {
            let intent = intent_picker(ui, "Output intent", output.perceptual);
            if intent != output.perceptual {
                let profile = output.profile.clone();
                self.request(ui.ctx(), move || Output::prepare(profile, intent));
            }
        }
    }
}
