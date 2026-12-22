//! One explicit output choice per export batch. Never inherit a monitor transform.
#[cfg(test)]
#[path = "ui_export_profile_tests.rs"]
mod tests;

use crate::ui_screen::{
    load,
    mapping::{choose, confirm, intent, intent_picker, Alternative, Prepared},
    profile_error, Named,
};
use egui::{Context, Ui};
use rpe_icc::Transform;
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
        Self::build(profile, perceptual).map_err(profile_error)
    }

    fn build(profile: Arc<Named>, perceptual: bool) -> Result<Self, rpe_icc::Error> {
        let transform = Transform::output(&profile.profile, intent(perceptual))?;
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
    pending: Option<mpsc::Receiver<Result<Prepared<Output>, String>>>,
    error: Option<String>,
    offer: Option<Alternative<Output>>,
}

impl Selection {
    pub(crate) fn ready(&self) -> bool {
        self.pending.is_none() && self.error.is_none() && self.offer.is_none()
    }

    fn request(
        &mut self,
        ctx: &Context,
        prepare: impl FnOnce() -> Result<Prepared<Output>, String> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.offer = None;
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
            Ok(Prepared::Ready(output)) => self.selected = Some(output),
            Ok(Prepared::Ask(offer)) => self.offer = Some(offer),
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
        crate::v2::setting_row(ui, "Output profile", help, |ui| {
            ui.add(egui::Label::new(current).truncate())
                .on_hover_text(format!("{current}\n{help}"));
        });
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Preparing profile…");
            });
            return;
        }
        if let Some(next) = confirm(ui, &mut self.offer) {
            self.selected = Some(next);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            if ui.button("Keep current profile").clicked() {
                self.error = None;
            }
        }
        ui.horizontal_wrapped(|ui| {
            if crate::v2::help(ui.button("Choose profile…"), help).clicked() {
                if let Some(path) = picker() {
                    let intent = self.selected.as_ref().is_some_and(|o| o.perceptual);
                    self.request(ui.ctx(), move || {
                        let profile = load(path)?;
                        choose(&profile.label, intent, |mode| {
                            Output::build(profile.clone(), mode)
                        })
                    });
                }
            }
            if let Some((profile, intent)) = proof {
                if ui
                    .button("Use proof profile")
                    .on_hover_text("Use the profile and intent selected for soft proofing.")
                    .clicked()
                {
                    self.request(ui.ctx(), move || {
                        Output::prepare(profile, intent).map(Prepared::Ready)
                    });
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
                self.request(ui.ctx(), move || {
                    Output::prepare(profile, intent).map(Prepared::Ready)
                });
            }
        }
    }
}
