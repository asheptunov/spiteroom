//! Export options, progress and native handoff from Develop.
use eframe::egui;

use super::{tablet, PreviewApp};
use crate::render::{ExportOutput, ExportTask};

impl PreviewApp {
    pub(super) fn export_modal_open(&self) -> bool {
        self.export_options
            || self.export.is_some()
            || self.export_error.is_some()
            || sharing_export()
    }

    fn export_dimensions(&self) -> Option<(usize, usize)> {
        let shown = self.shown?;
        let recipe = self.edits.working();
        let swaps = |orientation: Option<rpe_core::Orientation>| {
            orientation.is_some_and(rpe_core::Orientation::swaps_dimensions)
        };
        let (mut width, mut height) = shown.oriented_size;
        if swaps(shown.orientation) != swaps(recipe.orientation) {
            std::mem::swap(&mut width, &mut height);
        }
        Some(rpe_core::geometry::crop_output_size(
            width,
            height,
            recipe.crop.as_ref(),
        ))
    }

    fn start_export(&mut self) {
        if self.before || self.settled_edit().is_none() {
            return;
        }
        if let Some(worker) = &self.worker {
            if !self.edits.commit() {
                self.export_error =
                    Some(self.edits.error().unwrap_or("Could not save edits.").into());
                return;
            }
            self.photo.clear_detail(worker);
            self.export = Some(worker.start_export(
                self.edits.working().clone(),
                self.filename.clone(),
                self.export_quality,
            ));
            self.export_error = None;
        }
    }

    pub(super) fn poll_export(&mut self) {
        if let Some(error) = take_share_error() {
            self.export_error = Some(error);
        }
        let Some(result) = self.export.as_ref().and_then(ExportTask::poll) else {
            return;
        };
        let task = self.export.take().unwrap();
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.cancelled())
        {
            self.export_error = Some("Export interrupted. Try again.".into());
            return;
        }
        if task.cancelled() {
            return;
        }
        self.export_error = match result {
            Ok(output) => share_export(output).err(),
            Err(error) => Some(error),
        };
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        if self.export_options {
            let response = tablet::dialog("export-options", ctx).show(ctx, |ui| {
                ui.set_width(300.0);
                ui.heading("Export JPEG");
                ui.label("Embedded sRGB profile");
                ui.label("Original metadata will be omitted.");
                ui.add_space(12.0);
                if let Some((width, height)) = self.export_dimensions() {
                    ui.horizontal(|ui| {
                        ui.label("Size");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(format!("{width} × {height} pixels"));
                        });
                    });
                }
                ui.horizontal(|ui| {
                    let label = ui.label("Quality");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().slider_width = 150.0;
                        ui.add(egui::Slider::new(&mut self.export_quality, 1..=100))
                            .labelled_by(label.id);
                    });
                });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized([88.0, 44.0], egui::Button::new("Continue"))
                        .clicked()
                    {
                        self.export_options = false;
                        self.start_export();
                    }
                    if ui
                        .add_sized(
                            [88.0, 44.0],
                            egui::Button::new("Cancel").stroke(egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgb(180, 76, 76),
                            )),
                        )
                        .clicked()
                    {
                        self.export_options = false;
                    }
                });
            });
            if response.should_close() {
                self.export_options = false;
            }
        }

        if let Some(task) = &self.export {
            tablet::dialog("export-progress", ctx).show(ctx, |ui| {
                ui.set_width(300.0);
                ui.heading(if task.cancelled() {
                    "Cancelling export"
                } else {
                    "Exporting JPEG"
                });
                ui.add_space(12.0);
                ui.add(
                    egui::ProgressBar::new(task.progress())
                        .desired_height(18.0)
                        .show_percentage(),
                );
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(!task.cancelled(), |ui| {
                        if ui
                            .add_sized(
                                [88.0, 44.0],
                                egui::Button::new("Cancel").stroke(egui::Stroke::new(
                                    1.0,
                                    egui::Color32::from_rgb(180, 76, 76),
                                )),
                            )
                            .clicked()
                            || ctx.input(|input| input.key_pressed(egui::Key::Escape))
                        {
                            task.cancel();
                        }
                    });
                });
            });
        }
        if let Some(error) = &self.export_error {
            let response = tablet::dialog("export-error", ctx).show(ctx, |ui| {
                ui.set_width(300.0);
                ui.heading("Export unavailable");
                ui.label(error);
                ui.add_sized([88.0, 44.0], egui::Button::new("Close"))
                    .clicked()
            });
            if response.inner || response.should_close() {
                self.export_error = None;
            }
        }
    }
}

#[cfg(target_os = "ios")]
pub(super) fn sharing_export() -> bool {
    extern "C" {
        fn spiteroom_export_sharing() -> bool;
    }
    unsafe { spiteroom_export_sharing() }
}

#[cfg(not(target_os = "ios"))]
pub(super) fn sharing_export() -> bool {
    false
}

#[cfg(target_os = "ios")]
fn share_export(output: ExportOutput) -> Result<(), String> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    extern "C" {
        fn spiteroom_share_export(path: *const std::ffi::c_char) -> bool;
    }
    let path = CString::new(output.path().as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    output.mark_handoff()?;
    if unsafe { spiteroom_share_export(path.as_ptr()) } {
        output.handoff();
        Ok(())
    } else {
        Err("Could not open the share sheet. Try again.".into())
    }
}

#[cfg(not(target_os = "ios"))]
fn share_export(_: ExportOutput) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "ios")]
fn take_share_error() -> Option<String> {
    use std::ffi::{c_char, CStr};
    extern "C" {
        fn spiteroom_export_error() -> *const c_char;
    }
    let pointer = unsafe { spiteroom_export_error() };
    (!pointer.is_null()).then(|| {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    })
}
#[cfg(not(target_os = "ios"))]
fn take_share_error() -> Option<String> {
    None
}

#[cfg(test)]
#[path = "app_export_tests.rs"]
mod tests;
