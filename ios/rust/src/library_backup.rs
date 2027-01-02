//! Gallery-owned catalog tasks. The UI has one exclusive operation at a time.
#[cfg(target_os = "ios")]
use super::{EmptyApp, Registry};
use crate::local_backup::{self, Backup};
use eframe::egui;
use std::{path::Path, sync::mpsc};
#[cfg(target_os = "ios")]
use std::{rc::Rc, sync::Arc};

#[derive(Clone)]
enum Action {
    Create,
    Restore(String),
}

#[cfg(target_os = "ios")]
enum Task {
    Create,
    Restore {
        catalog: rpe_catalog::Catalog,
        name: String,
    },
}

struct Flight {
    receive: mpsc::Receiver<Result<String, String>>,
    label: &'static str,
    restoring: bool,
}

#[derive(Default)]
pub(super) struct CatalogBackups {
    entries: Option<Vec<Backup>>,
    confirm: Option<Backup>,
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
                            self.confirm = Some(entry.clone());
                        }
                    });
                });
            }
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
        let Some(entry) = self.confirm.clone() else {
            return;
        };
        let response = modal.show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 440.0));
            ui.horizontal(|ui| {
                ui.heading("Restore catalog?");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() { self.confirm = None; }
                });
            });
            ui.label(format!("{} · {} photos", backup_date(&entry), entry.photos));
            if entry.missing_sources > 0 { ui.label(missing_sources_notice(entry.missing_sources)); }
            ui.label("Photos added and edits made after this backup will disappear from the catalog. A backup of your current catalog will be created first.");
            ui.separator();
            ui.horizontal(|ui| {
                if ui.add_sized([76.0, 44.0], egui::Button::new("Cancel")).clicked() { self.confirm = None; }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let restore = egui::Button::new("Restore catalog").stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED)).min_size(egui::vec2(120.0, 44.0));
                    if ui.add_enabled(ready, restore).clicked() {
                        self.confirm = None;
                        self.pending = Some(Action::Restore(entry.name));
                        self.message = None;
                    }
                });
            });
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
impl EmptyApp {
    pub(super) fn backup_ready(&self) -> bool {
        self.gallery_ready()
            && !self.proof_session.work_pending()
            && !self.info.is_open()
            && !self.organization.modal_open()
            && !self.paste_pending
            && self.catalog.is_some()
    }

    pub(super) fn poll_backups(&mut self, ctx: &egui::Context) {
        if let Some(worker) = &self.backups.flight {
            let result = match worker.receive.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("Catalog task interrupted. Reopen the library to retry.".into()),
            };
            let restoring = worker.restoring;
            self.backups.flight = None;
            self.backups.message = Some(result.unwrap_or_else(|error| error));
            if restoring {
                self.reload_after_restore();
            } else if let Some(path) = &self.registry_path {
                self.backups.refresh(path);
            }
        }
        if self.backups.pending.is_none() {
            return;
        }
        self.thumbs.update(ctx, None, &[], |_| None);
        self.inspection_thumbs.update(ctx, None, &[], |_| None);
        if !self.recovery_ready()
            || self.proof_session.work_pending()
            || !self.thumbs.idle()
            || !self.inspection_thumbs.idle()
            || self.retiring.is_some()
            || !self.imports.ready()
            || crate::files::busy()
            || self.batch_export.active()
            || self.preview.is_some()
            || self.inspection.is_some()
        {
            return;
        }
        let action = self.backups.pending.take().unwrap();
        let Some(path) = self.registry_path.clone() else {
            return;
        };
        let task = match action {
            Action::Create => Task::Create,
            Action::Restore(name) => {
                self.info = Default::default();
                let Some(catalog) = self.catalog.take() else {
                    return;
                };
                match Rc::try_unwrap(catalog) {
                    Ok(catalog) => Task::Restore { catalog, name },
                    Err(catalog) => {
                        self.catalog = Some(catalog);
                        self.backups.message =
                            Some("Finish the current library task and try again.".into());
                        return;
                    }
                }
            }
        };
        let restoring = matches!(&task, Task::Restore { .. });
        let label = if restoring {
            "Restoring catalog…"
        } else {
            "Creating catalog backup…"
        };
        let (sender, receive) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = match task {
                Task::Create => local_backup::create_online(&path).map(|backup| {
                    if backup.missing_sources == 0 {
                        "Catalog backup created.".into()
                    } else {
                        format!(
                            "Catalog backup created. {}.",
                            missing_sources_notice(backup.missing_sources)
                        )
                    }
                }),
                Task::Restore { catalog, name } => local_backup::restore(catalog, &path, &name)
                    .map(|_| {
                        "Catalog restored. The previous catalog is available in backups.".into()
                    }),
            }
            .map_err(|error| error.to_string());
            let result = match result {
                Err(error) if restoring => match local_backup::resume_restore(&path) {
                    Ok(true) => Ok("Catalog restore completed after an interruption.".into()),
                    Ok(false) => Err(error),
                    Err(recovery) => Err(format!(
                        "{error}. Could not complete the restore: {recovery}"
                    )),
                },
                result => result,
            };
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.backups.flight = Some(Flight {
            receive,
            label,
            restoring,
        });
    }

    fn reload_after_restore(&mut self) {
        let Some(path) = self.registry_path.clone() else {
            return;
        };
        self.backups.refresh(&path);
        self.assets.clear();
        self.unresolved_legacy.clear();
        self.selection = Default::default();
        self.paste_history.clear();
        self.thumbs.reset();
        self.inspection_thumbs.reset();
        self.organization = Default::default();
        self.browse = Default::default();
        self.scope_assets = 0;
        let loaded = (|| -> Result<_, String> {
            local_backup::resume_restore(&path).map_err(|error| error.to_string())?;
            let registry = Registry::load(&path)?;
            let catalog = crate::catalog_session::open_local(&path)?;
            let unresolved = super::missing_registry_entries(&registry, &catalog)?;
            self.organization
                .reload(&catalog)
                .map_err(|error| error.to_string())?;
            Ok((registry, catalog, unresolved))
        })();
        match loaded {
            Ok((registry, catalog, unresolved)) => {
                self.registry = Arc::new(registry);
                self.catalog = Some(Rc::new(catalog));
                self.unresolved_legacy = unresolved;
                self.refresh_assets();
                self.recover_edit();
            }
            Err(error) => {
                self.registry_path = None;
                self.backups.message = None;
                self.error = Some(format!(
                    "Could not reopen the photo library after the catalog task. {error}"
                ));
            }
        }
    }
}

#[cfg(test)]
#[path = "library_backup_tests.rs"]
mod tests;
