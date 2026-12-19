//! Catalog menu, settings and deliberate transition confirmation.
use super::*;
use catalog_flow::CatalogRequest;

impl RpeApp {
    pub(crate) fn catalog_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("New Catalog…").clicked() {
            self.catalog_flow.request = platform::pick_catalog(true).map(CatalogRequest::New);
            ui.close();
        }
        if ui.button("Open Catalog…").clicked() {
            self.catalog_flow.request = platform::pick_catalog(false).map(CatalogRequest::Open);
            ui.close();
        }
        ui.menu_button("Open Recent", |ui| {
            v2::menu(ui);
            if self.catalog_flow.preferences.recent.is_empty() {
                ui.weak("No recent catalogs");
            }
            for path in &self.catalog_flow.preferences.recent {
                let current = self.session.catalog.path() == Some(path.as_path());
                if ui
                    .selectable_label(current, path.display().to_string())
                    .clicked()
                {
                    self.catalog_flow.request = Some(CatalogRequest::Open(path.clone()));
                    ui.close();
                }
            }
        });
        if !v2::enabled(ui.ctx()) && ui.button("Catalog Settings…").clicked() {
            self.catalog_flow.settings_open = true;
            self.refresh_catalog_backups();
            ui.close();
        }
        ui.separator();
    }

    pub(crate) fn refresh_catalog_backups(&mut self) {
        let Some(path) = self.session.catalog.path() else {
            return;
        };
        match rpe_catalog::list_backups(path) {
            Ok(backups) => {
                self.catalog_flow.backups = backups;
                self.catalog_flow.error = None;
            }
            Err(e) => self.catalog_flow.error = Some(format!("Couldn't list backups: {e}")),
        }
    }

    pub(crate) fn catalog_settings_ui(&mut self, ctx: &egui::Context) {
        if !self.catalog_flow.settings_open {
            return;
        }
        if v2::enabled(ctx) {
            self.catalog_flow.settings_open = false;
            self.open_settings_overlay();
            if let Some(o) = &mut self.overlays.settings {
                o.tab = SettingsTab::Catalog;
            }
            ctx.request_repaint();
            return;
        }
        let mut open = true;
        egui::Window::new("Catalog Settings")
            .open(&mut open)
            .resizable(true)
            .show(ctx, |ui| {
                self.catalog_preferences(ui);
            });
        self.catalog_flow.settings_open = open;
    }

    pub(crate) fn catalog_preferences(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.session.catalog.path().map(Path::to_path_buf) else {
            ui.label("This catalog is in memory.");
            return;
        };
        let ctx = ui.ctx().clone();
        crate::ui_settings_overlay::heading(
            ui,
            &path.file_stem().unwrap_or_default().to_string_lossy(),
        );
        ui.label(path.display().to_string());
        ui.label(format!("{} photos", self.assets.len()));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Copy Path").clicked() {
                ctx.copy_text(path.display().to_string());
            }
            if ui.button("Show in Folder").clicked() {
                if let Err(e) = platform::reveal_path(&path) {
                    self.catalog_flow.error = Some(e);
                }
            }
            if ui.button("Check Catalog Integrity…").clicked() {
                self.open_integrity_overlay();
            }
        });
        ui.separator();
        crate::ui_settings_overlay::heading(ui, "Backups");
        ui.label(if v2::enabled(ui.ctx()) {
            "Catalog backups save organization and edits. Back up original photos separately."
        } else {
            "Catalog backups contain organization and edits, not your original photo files."
        });
        let directory = rpe_catalog::backup::backups_dir(&path);
        ui.label(directory.display().to_string());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Show Backup Folder").clicked() {
                if let Err(e) = open::that(&directory) {
                    self.catalog_flow.error = Some(e.to_string());
                }
            }
            if ui.button("Back Up Now").clicked() {
                match self.session.catalog.backup(BackupReason::Manual) {
                    Ok(info) => {
                        self.status = format!("Backed up to {}", info.path.display());
                        self.refresh_catalog_backups();
                    }
                    Err(e) => self.catalog_flow.error = Some(format!("Backup failed: {e}")),
                }
            }
            if ui.button("Refresh").clicked() {
                self.refresh_catalog_backups();
            }
        });
        if let Some(info) = self.catalog_flow.backups.first() {
            ui.label(format!(
                "Last successful backup: {}",
                info.created_at_display()
            ));
        } else {
            ui.weak("No backups found. Choose Back Up Now to create one.");
        }
        egui::ScrollArea::vertical()
            .max_height(250.0)
            .show(ui, |ui| {
                for backup in &self.catalog_flow.backups {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{} · {}",
                            backup.created_at_display(),
                            backup.reason.as_str()
                        ));
                        if ui.button("Restore…").clicked() {
                            self.catalog_flow.request =
                                Some(CatalogRequest::Restore(backup.clone()));
                        }
                    });
                }
            });
        if let Some(error) = &self.catalog_flow.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    pub(crate) fn catalog_transition_ui(&mut self, ctx: &egui::Context) {
        if self.catalog_flow.request.is_none() {
            return;
        }
        if let Some(CatalogRequest::Open(path)) = &self.catalog_flow.request {
            if catalog_lifecycle::is_current(self, path) {
                self.catalog_flow.request = None;
                return;
            }
        }
        let modal = self.crop_edit().is_some() || self.mask_edit().is_some();
        let restore = matches!(self.catalog_flow.request, Some(CatalogRequest::Restore(_)));
        let busy = self.import_flow.importer.is_busy()
            || self.export_flow.exporter.is_busy()
            || self.subject.is_busy();
        self.catalog_flow.waited_for_jobs |= busy;
        if !modal && !restore && !busy && !self.catalog_flow.waited_for_jobs {
            self.catalog_flow.approved = true;
            return;
        }
        egui::Modal::new(egui::Id::new("catalog_transition")).show(ctx, |ui| {
            ui.heading("Change catalog");
            if let Some(CatalogRequest::Restore(info)) = &self.catalog_flow.request {
                ui.label(format!("Restore backup from {} to {}? Changes since this backup will be replaced. The current database will be preserved.", info.created_at_display(), self.session.catalog.path().unwrap_or(Path::new("")).display()));
            }
            if busy {
                ui.label("Wait for import, export, and subject selection to finish, then retry.");
                if self.import_flow.importer.is_busy() && ui.button("Cancel import").clicked() { self.import_flow.importer.cancel(); }
            } else if modal {
                ui.label("Apply or discard the current edit mode before continuing.");
                if ui.button("Apply edit").clicked() { self.set_develop_tool_mode(DevelopToolMode::Edit); }
                if self.crop_edit().is_some() && ui.button("Discard crop").clicked() {
                    self.cancel_crop(); self.set_develop_tool_mode(DevelopToolMode::Edit);
                }
                if self.mask_edit().is_some() && ui.button("Discard mask edits").clicked() {
                    if let Some(entered) = self.catalog_flow.mask_entry.take() {
                        self.develop.replace_working(entered, &mut self.canvas);
                        self.commit_edit();
                    }
                    self.set_develop_tool_mode(DevelopToolMode::Edit);
                }
            } else if ui.button(if restore { "Restore backup" } else { "Continue" }).clicked() {
                self.catalog_flow.approved = true;
                self.catalog_flow.waited_for_jobs = false;
            }
            if ui.button("Cancel").clicked() {
                self.catalog_flow.request = None; self.catalog_flow.approved = false;
                self.catalog_flow.waited_for_jobs = false;
            }
        });
    }
}
