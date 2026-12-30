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
        let window = egui::Window::new("Catalog Settings")
            .open(&mut open)
            .resizable(true)
            .show(ctx, |ui| {
                self.catalog_preferences(ui, None);
            });
        crate::v2_focus::hold(&window);
        self.catalog_flow.settings_open = open && !crate::input_owner::escape_dialog(ctx);
    }

    pub(crate) fn catalog_preferences(
        &mut self,
        ui: &mut egui::Ui,
        sharing: Option<&mut crate::ui_agent_sharing::Pending>,
    ) {
        let Some(path) = self.session.catalog.path().map(Path::to_path_buf) else {
            ui.label("This catalog is in memory.");
            return;
        };
        let ctx = ui.ctx().clone();
        crate::ui_settings_overlay::heading(
            ui,
            &path.file_stem().unwrap_or_default().to_string_lossy(),
        );
        ui.horizontal_wrapped(|ui| {
            location(ui, &path);
            if v2::icon(ui, "Copy path", "copy").clicked() {
                ctx.copy_text(path.display().to_string());
            }
            if right(ui, folder()) {
                if let Err(e) = platform::reveal_path(&path) {
                    self.catalog_flow.error = Some(e);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "{} photos · Quick check on open",
                self.assets.len()
            ));
            if right(ui, "Check integrity") {
                self.open_integrity_overlay();
            }
        });
        crate::catalog_lifecycle::schedule::row(ui, self, &path, "deep", "Deep integrity check");
        if let Err(e) = crate::ui_agent_sharing::section(ui, &path, sharing) {
            self.catalog_flow.error = Some(e);
        }
        crate::ui_settings_overlay::heading(ui, "Scheduled backups");
        crate::catalog_lifecycle::schedule::row(ui, self, &path, "backup", "Backup frequency");
        let directory = rpe_catalog::backup::backups_dir(&path);
        ui.horizontal_wrapped(|ui| {
            location(ui, &directory);
            if v2::icon(ui, "Refresh backups", "refresh").clicked() {
                self.refresh_catalog_backups();
            }
            if right(ui, folder()) {
                if let Err(e) = open::that(&directory) {
                    self.catalog_flow.error = Some(e.to_string());
                }
            }
        });
        ui.label(if v2::enabled(ui.ctx()) {
            "Catalog backups save organization and edits. Back up original photos separately."
        } else {
            "Catalog backups contain organization and edits, not your original photo files."
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Manual backup");
            if right(ui, "Back Up Now") {
                match self.session.catalog.backup(BackupReason::Manual) {
                    Ok(info) => {
                        self.status = format!("Backed up to {}", info.path.display());
                        self.refresh_catalog_backups();
                    }
                    Err(e) => self.catalog_flow.error = Some(format!("Backup failed: {e}")),
                }
            }
        });
        crate::ui_settings_overlay::heading(ui, "Backups");
        if self.catalog_flow.backups.is_empty() {
            ui.weak("No backups yet. Choose Back Up Now to create one.");
        }
        egui::ScrollArea::vertical()
            .max_height(250.0)
            .show(ui, |ui| {
                for backup in &self.catalog_flow.backups {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{} ({}) · {}",
                            backup.created_at_display(),
                            relative(chrono::Utc::now().naive_utc() - backup.created_at),
                            backup.reason.as_str()
                        ));
                        if right(ui, "Restore…") {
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
        if self.catalog_flow.upgrade.is_some() {
            crate::catalog_upgrade::modal(ctx, &mut self.catalog_flow.upgrade);
            return;
        }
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
            || self.overlays.copy.is_busy()
            || self.subject.is_busy()
            || self.overlays.rename.is_busy();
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
                ui.label("Wait for import, export, copying, renaming, and subject selection to finish, then retry.");
                if self.import_flow.importer.is_busy() && ui.button("Cancel import").clicked() { self.import_flow.importer.cancel(); }
                if self.overlays.copy.is_busy() && !self.overlays.copy.is_cancelling() && ui.button("Cancel copy").clicked() { self.overlays.copy.cancel(); }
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

/// Classic UI's buttons have words on them, which need a row of their own.
fn location(ui: &mut egui::Ui, path: &Path) {
    ui.label(path.display().to_string());
    if !v2::enabled(ui.ctx()) {
        ui.end_row();
    }
}
fn right(ui: &mut egui::Ui, label: &str) -> bool {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.button(label).clicked()
    })
    .inner
}
pub(crate) fn folder() -> &'static str {
    if cfg!(windows) {
        "Show in Explorer"
    } else if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in folder"
    }
}
pub(crate) fn relative(age: chrono::Duration) -> String {
    let s = age.num_seconds().unsigned_abs();
    if s < 60 {
        return if age < chrono::Duration::zero() {
            "in less than a minute"
        } else {
            "<1m ago"
        }
        .into();
    }
    let (n, unit) = if s < 3600 {
        (s / 60, "minute")
    } else if s < 86400 {
        (s / 3600, "hour")
    } else {
        (s / 86400, "day")
    };
    let what = format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    if age.num_seconds() < 0 {
        format!("in {what}")
    } else {
        format!("{what} ago")
    }
}
pub(super) fn updates(ui: &mut egui::Ui, busy: bool, last: Option<&str>, current: bool) -> bool {
    let age = last
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| chrono::Utc::now() - d.to_utc());
    let gallery = v2::enabled(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
        ui.weak(crate::catalog_upgrade::build_label());
    });
    if rpe_catalog::compatibility::KIND == "development" {
        ui.weak("This development build may create catalogs that older releases can’t open.");
    }
    ui.horizontal(|ui| {
        if busy {
            ui.add(egui::Spinner::new().size(if gallery { 16.0 } else { 14.0 }));
            ui.weak("Checking for updates…");
        } else {
            if current && age.is_some_and(|d| d.num_hours() < 24) {
                ui.strong("Up to date");
            }
            ui.weak(age.map_or_else(
                || "No recent check".into(),
                |d| format!("Last checked {}", crate::ui_catalog::relative(d)),
            ));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(!busy, |ui| v2::icon(ui, "Check now", "refresh").clicked())
                .inner
        })
        .inner
    })
    .inner
}

#[test]
fn formats_time() {
    assert_eq!(relative(chrono::Duration::seconds(5)), "<1m ago");
    assert_eq!(relative(chrono::Duration::minutes(1)), "1 minute ago");
    assert_eq!(relative(chrono::Duration::hours(-3)), "in 3 hours");
}
