//! Gallery-owned catalog tasks. The UI has one exclusive operation at a time.
use crate::local_backup::{self, Backup};
use eframe::egui;
use rpe_catalog::AssetId;
use std::{path::Path, sync::mpsc};

#[derive(Clone)]
enum Action {
    Create,
    Restore(String),
    Remove(Vec<AssetId>),
    Rename(AssetId, String, String),
}

#[derive(Clone)]
enum Confirmation {
    Restore(Backup),
    Remove(Vec<AssetId>),
    Rename(AssetId, String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChangeStatus {
    Unchanged,
    Changed,
    Unresolved,
}

struct Completion {
    message: String,
    status: ChangeStatus,
}

impl Completion {
    fn rename_failed(path: &Path, failure: crate::local_rename::RenameFailure) -> Self {
        use crate::local_rename::RenameFailure;
        match failure {
            RenameFailure::Refused(error) => Self {
                message: format!("Could not rename original. {error}"),
                status: ChangeStatus::Unchanged,
            },
            RenameFailure::Published(error) => match crate::local_rename::resume(path) {
                Ok(true) => Self {
                    message: "Original renamed after an interruption.".into(),
                    status: ChangeStatus::Changed,
                },
                Ok(false) => Self {
                    message: format!("Could not verify the original rename. {error}"),
                    status: ChangeStatus::Unresolved,
                },
                Err(recovery) => Self {
                    message: format!("Could not finish renaming. {recovery}"),
                    status: ChangeStatus::Unresolved,
                },
            },
        }
    }

    fn replacement_failed(
        path: &Path,
        error: &(dyn std::error::Error + 'static),
        removing: bool,
    ) -> Self {
        match local_backup::resume_after_failure(path, error) {
            Ok(true) => Self {
                message: "Catalog change completed after an interruption.".into(),
                status: ChangeStatus::Changed,
            },
            Ok(false) => Self {
                message: if removing {
                    format!("Could not remove photos. {error}")
                } else {
                    error.to_string()
                },
                status: ChangeStatus::Unchanged,
            },
            Err(recovery) => Self {
                message: format!("{error}. Could not complete the catalog change: {recovery}"),
                status: ChangeStatus::Unresolved,
            },
        }
    }
}

struct Flight {
    receive: mpsc::Receiver<Completion>,
    label: &'static str,
    replacing: bool,
    renaming: bool,
}

#[derive(Default)]
pub(super) struct CatalogBackups {
    entries: Option<Vec<Backup>>,
    confirm: Option<Confirmation>,
    focus_confirmation: bool,
    pending: Option<Action>,
    flight: Option<Flight>,
    message: Option<String>,
}

impl CatalogBackups {
    pub(super) fn active(&self) -> bool {
        self.pending.is_some() || self.flight.is_some()
    }

    pub(super) fn confirming(&self) -> bool {
        self.confirm.is_some()
    }

    pub(super) fn running(&self) -> bool {
        self.flight.is_some()
    }

    fn refresh(&mut self, path: &Path) {
        match local_backup::list(path) {
            Ok(entries) => self.entries = Some(entries),
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    pub(super) fn show_progress(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(if self.pending.is_some() {
                "Waiting for library tasks…"
            } else {
                self.flight
                    .as_ref()
                    .map_or("Working…", |flight| flight.label)
            });
        });
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, path: Option<&Path>, ready: bool) {
        ui.separator();
        ui.heading("Catalog backups");
        ui.label("Back up your library, edits, versions and history on this iPad. Catalog backups exclude original photo files.");
        if self.active() {
            self.show_progress(ui);
            return;
        }
        let Some(path) = path else {
            ui.label("Photo library is unavailable.");
            self.show_notice(ui);
            return;
        };
        if self.entries.is_none() {
            self.refresh(path);
        }
        let allow = ready && self.confirm.is_none();
        ui.horizontal(|ui| {
            ui.label("Backup");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        allow,
                        egui::Button::new("Create backup").min_size(egui::vec2(140.0, 44.0)),
                    )
                    .clicked()
                {
                    self.pending = Some(Action::Create);
                    self.message = None;
                }
            });
        });
        if !ready {
            ui.label("Finish the current library task to back up or restore.");
        }
        self.show_notice(ui);
        if let Some(entries) = &self.entries {
            if entries.is_empty() {
                ui.label("No catalog backups yet.");
            }
            for entry in entries {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 100.0).max(70.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 44.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_max_width(width);
                            ui.horizontal_wrapped(|ui| {
                                let date = backup_date(entry);
                                ui.add(egui::Label::new(&date).truncate())
                                    .on_hover_text(date);
                                ui.label(format!("{} photos", entry.photos));
                                if entry.before_restore {
                                    ui.label("Before restore");
                                } else if entry.before_removal {
                                    ui.label("Before removal");
                                }
                            });
                            if entry.missing_sources > 0 {
                                ui.label(missing_sources_notice(entry.missing_sources));
                            }
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                allow,
                                egui::Button::new("Restore…").min_size(egui::vec2(92.0, 44.0)),
                            )
                            .clicked()
                        {
                            self.confirm = Some(Confirmation::Restore(entry.clone()));
                            self.focus_confirmation = true;
                        }
                    });
                });
            }
        }
    }

    pub(super) fn remove_button(&mut self, ui: &mut egui::Ui, ids: &[AssetId], ready: bool) {
        if ui
            .add_enabled(
                ready && !ids.is_empty(),
                egui::Button::new("Remove from catalog…").min_size(egui::vec2(120.0, 44.0)),
            )
            .clicked()
        {
            self.confirm = Some(Confirmation::Remove(ids.to_vec()));
            self.focus_confirmation = true;
            self.message = None;
        }
    }

    pub(super) fn rename_button(
        &mut self,
        ui: &mut egui::Ui,
        local: Option<(AssetId, &str)>,
        ready: bool,
    ) {
        if ui
            .add_enabled(
                ready && local.is_some(),
                egui::Button::new("Rename original…").min_size(egui::vec2(120.0, 44.0)),
            )
            .clicked()
        {
            if let Some((id, filename)) = local {
                let stem = Path::new(filename)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_owned();
                self.confirm = Some(Confirmation::Rename(id, filename.into(), stem));
                self.focus_confirmation = true;
                self.message = None;
            }
        }
        if ready && local.is_none() {
            ui.label("Select one photo copied to this iPad to rename it.");
        }
    }

    pub(super) fn show_notice(&self, ui: &mut egui::Ui) {
        if let Some(message) = &self.message {
            ui.label(message);
        }
    }

    pub(super) fn show_confirmation(
        &mut self,
        ctx: &egui::Context,
        ready: bool,
        modal: egui::Modal,
    ) {
        let Some(mut confirmation) = self.confirm.clone() else {
            return;
        };
        let focus_confirmation = std::mem::take(&mut self.focus_confirmation);
        let response = modal.show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(160.0, 440.0));
            let stacked = ui.available_width() < 236.0;
            let (title, label, mut action) = match &confirmation {
                Confirmation::Restore(entry) => (
                    "Restore catalog?".into(),
                    "Restore catalog",
                    Action::Restore(entry.name.clone()),
                ),
                Confirmation::Rename(id, old, stem) => ("Rename original?".into(), "Rename original", Action::Rename(*id, old.clone(), stem.clone())),
                Confirmation::Remove(ids) => (
                    if ids.len() == 1 { "Remove photo from catalog?".into() } else { format!("Remove {} photos from catalog?", ids.len()) },
                    "Remove from catalog",
                    Action::Remove(ids.clone()),
                ),
            };
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 64.0).max(80.0);
                ui.add_sized([width, 24.0], egui::Label::new(egui::RichText::new(title).heading()).wrap());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_sized([44.0, 44.0], egui::Button::new("Close")).clicked() { self.confirm = None; }
                });
            });
            let footer_height = if stacked { 108.0 } else { 60.0 };
            let body_height = (ctx.content_rect().height() - ui.min_rect().height() - 64.0 - footer_height).max(32.0);
            egui::ScrollArea::vertical()
                .max_height(body_height)
                .show(ui, |ui| match &mut confirmation {
                Confirmation::Restore(entry) => {
                    ui.label(format!("{} · {} photos", backup_date(entry), entry.photos));
                    if entry.missing_sources > 0 { ui.label(missing_sources_notice(entry.missing_sources)); }
                    ui.label("Photos added and edits made after this backup will disappear from the catalog. A backup of your current catalog will be created first.");
                }
                Confirmation::Rename(id, old, stem) => {
                    ui.label(format!("Current filename: {old}"));
                    let label = ui.label("New name (without extension)");
                    ui.add_sized([ui.available_width(), 44.0], egui::TextEdit::singleline(stem).vertical_align(egui::Align::Center).margin(egui::Margin::symmetric(8, 4))).labelled_by(label.id);
                    ui.label("Rename the copy on this iPad, including its XMP sidecars and every frame of the original.");
                    match rpe_catalog::rename::private_copy::filename(Path::new(old), stem) {
                        Ok(new) if new.to_uppercase() != old.to_uppercase() => { ui.label(format!("New filename: {new}")); }
                        Ok(_) => { ui.label("Choose a different filename."); }
                        Err(problem) => { ui.label(problem.to_string()); }
                    }
                    action = Action::Rename(*id, old.clone(), stem.clone());
                    if self.confirm.is_some() { self.confirm = Some(confirmation.clone()); }
                }
                Confirmation::Remove(_) => {
                    ui.label("Remove the selected photos, their edits, versions, history, ratings, tags and album memberships from the catalog.");
                    ui.label("All original files will be kept, including private copies on this iPad.");
                    ui.label("A full catalog backup will be created first. Restore it in Settings, under Catalog backups, to recover these photos and roll back later catalog changes.");
                }
            });
            ui.separator();
            let footer = |ui: &mut egui::Ui| {
                let cancel_width = if stacked { ui.available_width() } else { 76.0 };
                let cancel = ui.add_sized([cancel_width, 44.0], egui::Button::new("Cancel"));
                if focus_confirmation { cancel.request_focus(); }
                if cancel.clicked() { self.confirm = None; }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let width = if stacked { ui.available_width() } else { 120.0 };
                    let mut button = egui::Button::new(label).min_size(egui::vec2(width, 44.0));
                    let valid = match &action {
                        Action::Rename(_, old, stem) => rpe_catalog::rename::private_copy::filename(Path::new(old), stem).is_ok_and(|new| new.to_uppercase() != old.to_uppercase()),
                        _ => { button = button.stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED)); true }
                    };
                    if ui.add_enabled(ready && valid, button).clicked() {
                        self.confirm = None;
                        self.pending = Some(action);
                        self.message = None;
                    }
                });
            };
            if stacked { ui.vertical(footer); } else { ui.horizontal(footer); }
        });
        if response.should_close() {
            self.confirm = None;
        }
    }
}

fn missing_sources_notice(count: usize) -> String {
    if count == 1 {
        "1 photo source needs reconnecting".into()
    } else {
        format!("{count} photo sources need reconnecting")
    }
}

fn backup_date(backup: &Backup) -> String {
    chrono::DateTime::from_timestamp_millis(backup.created)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%b %d, %Y %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown date".into())
}

#[cfg(target_os = "ios")]
#[path = "library_catalog_worker.rs"]
mod worker;

#[cfg(test)]
#[path = "library_backup_tests.rs"]
mod tests;
