//! Resolve dirty editing modes and failed catalog writes before navigation.
use super::{edit_history::DiscardOutcome, tablet, PanelMode, PreviewApp};
use eframe::egui;
use rpe_catalog::{AssetId, DevelopAction};

#[derive(Clone, Copy)]
pub(super) enum Leave {
    Gallery,
    Photo(AssetId),
    Invalidated { catalog_changed: bool },
}

impl PreviewApp {
    pub(super) fn publish_edit(&self) {
        self.edits.publish(match self.panel {
            PanelMode::Crop => DevelopAction::Crop,
            PanelMode::Masking => DevelopAction::Mask,
            _ => DevelopAction::Auto,
        });
    }

    pub(super) fn request_leave(&mut self, action: Leave) -> bool {
        if self.edits.save_failed()
            || self.ready_leave.is_some()
            || crate::pending_journal::clearing()
        {
            return false;
        }
        let dirty = self.masking.has_draft()
            || self
                .crop_edit
                .as_ref()
                .is_some_and(|crop| crop.dirty(&self.edits))
            || self
                .mask_entry
                .as_ref()
                .is_some_and(|entry| *entry != *self.edits.working());
        if dirty {
            self.masking.cancel_selection(self.worker.as_ref());
            self.leave = Some(action);
            false
        } else if self.resolve_leave(false) {
            if crate::pending_journal::clearing() {
                self.ready_leave = Some(action);
                false
            } else {
                true
            }
        } else {
            self.leave = Some(action);
            self.leave_choice = Some(false);
            false
        }
    }

    fn resolve_leave(&mut self, discard: bool) -> bool {
        if self.crop_edit.is_some() {
            self.finish_crop(discard);
        }
        if !discard && !self.masking.settle_drafts(&mut self.edits) {
            return false;
        }
        self.masking.cancel(self.worker.as_ref());
        self.masking.finish(&mut self.edits);
        self.active_control = None;
        if !self.edits.commit() {
            return false;
        }
        if discard {
            if let Some(entry) = &self.mask_entry {
                *self.edits.working_mut() = entry.clone();
                if !self.edits.commit_as(DevelopAction::Mask) {
                    return false;
                }
            }
        }
        self.mask_entry = None;
        self.publish_edit();
        self.submit(true);
        true
    }

    fn continue_leave(&mut self, discard: bool) {
        self.leave_choice = Some(discard);
        if self.resolve_leave(discard) {
            self.ready_leave = self.leave.take();
            self.leave_choice = None;
        }
    }

    fn resolve_failed_edit(&mut self, retry: bool) {
        let resolved = if retry {
            self.edits.retry_failed()
        } else {
            match self.edits.discard_failed() {
                Ok(outcome) => {
                    self.leave = None;
                    self.leave_choice = None;
                    if matches!(
                        outcome,
                        DiscardOutcome::RetirePhoto | DiscardOutcome::RetireCatalog
                    ) {
                        self.ready_leave = Some(Leave::Invalidated {
                            catalog_changed: outcome == DiscardOutcome::RetireCatalog,
                        });
                        self.masking.cancel(self.worker.as_ref());
                        if let Some(worker) = &self.worker {
                            worker.shutdown();
                        }
                        self.publish_edit();
                        return;
                    }
                    if outcome == DiscardOutcome::Reloaded {
                        self.crop_edit = None;
                        if self.panel == PanelMode::Crop {
                            self.panel = PanelMode::Adjust;
                        }
                        self.mask_entry = (self.panel == PanelMode::Masking)
                            .then(|| self.edits.working().clone());
                    }
                    true
                }
                Err(error) => {
                    self.edits.report_error(error);
                    false
                }
            }
        };
        if resolved {
            self.active_control = None;
            self.masking.cancel(self.worker.as_ref());
            self.masking.refresh_selection(self.edits.working());
            self.submit(true);
            if retry {
                if let Some(choice) = self.leave_choice {
                    self.continue_leave(choice);
                }
            }
        } else {
            self.publish_edit();
            crate::pending_journal::checkpoint();
        }
    }

    pub(super) fn pending_edit_dialog(&mut self, ctx: &egui::Context) {
        if self.edits.save_failed() {
            self.masking.cancel(self.worker.as_ref());
            let response = tablet::dialog("edit-save-failed", ctx).show(ctx, |ui| {
                ui.set_width(340.0_f32.min((ctx.content_rect().width() - 48.0).max(200.0)));
                ui.heading("Unsaved edit");
                ui.label(self.edits.error().unwrap_or("Could not save the edit."));
                if let Some(error) = crate::pending_journal::error() {
                    ui.label(format!("Could not save recovery copy: {error}"));
                }
                ui.label("Retry saving, or discard the unsaved edit.");
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new("Discard edit")
                                .stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED)),
                        )
                        .clicked()
                    {
                        return Some(false);
                    }
                    if ui.button("Retry").clicked() {
                        return Some(true);
                    }
                    None
                })
                .inner
            });
            if let Some(retry) = response.inner {
                self.resolve_failed_edit(retry);
            }
            return;
        }
        if crate::pending_journal::clearing() {
            cleanup_dialog(ctx);
            return;
        }
        let Some(_) = self.leave else {
            return;
        };
        let mode = if self.crop_edit.is_some() {
            "crop"
        } else {
            "mask edits"
        };
        let response = tablet::dialog("leave-edit", ctx).show(ctx, |ui| {
            ui.set_width(340.0_f32.min((ctx.content_rect().width() - 48.0).max(200.0)));
            ui.heading("Finish editing?");
            ui.label(format!(
                "Apply the {mode}, or discard changes made since entering the editing mode."
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.button("Cancel").clicked() {
                    return Some(None);
                }
                if ui
                    .add(
                        egui::Button::new("Discard")
                            .stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED)),
                    )
                    .clicked()
                {
                    return Some(Some(true));
                }
                if ui.button("Apply").clicked() {
                    return Some(Some(false));
                }
                None
            })
            .inner
        });
        match response.inner {
            Some(Some(discard)) => self.continue_leave(discard),
            Some(None) => {
                self.leave = None;
                self.leave_choice = None;
            }
            None if response.should_close() => {
                self.leave = None;
                self.leave_choice = None;
            }
            _ => {}
        }
    }
}

pub(super) fn cleanup_dialog(ctx: &egui::Context) {
    tablet::dialog("clear-recovery", ctx).show(ctx, |ui| {
        ui.set_width(340.0_f32.min((ctx.content_rect().width() - 48.0).max(200.0)));
        ui.heading("Finishing edit recovery");
        if let Some(error) = crate::pending_journal::error() {
            ui.label(format!("Could not remove the recovery file: {error}"));
            if crate::pending_journal::can_continue_cleanup() { ui.label("Your edit was saved. You can continue editing or retry removing the recovery file."); }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Retry").clicked() {
                    crate::pending_journal::retry_clear();
                }
                if crate::pending_journal::can_continue_cleanup() && ui.button("Continue").clicked()
                {
                    crate::pending_journal::continue_cleanup();
                }
            });
        } else {
            ui.spinner();
        }
    });
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
}

#[cfg(test)]
#[path = "app_pending_edit_tests.rs"]
mod tests;
