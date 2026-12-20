//! Startup recovery and confirmed backup restoration.
use super::*;

use crate::catalog_upgrade::{dialog, TITLE};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Workspace,
    Notice,
    Backups,
}

/// Keep the workspace empty until a catalog opens successfully.
pub(crate) struct RecoveryScreen {
    page: Page,
    create_error: Option<String>,
    catalog_path: PathBuf,
    pub(crate) error: String,
    pub(crate) backups: Vec<BackupInfo>,
    restore_error: Option<String>,
    confirm: Option<BackupInfo>,
    upgrade: Option<Box<crate::catalog_upgrade::Notice>>,
}

pub(crate) enum RecoveryOutcome {
    None,
    Recovered(Catalog),
    Quit,
}

impl RecoveryScreen {
    pub(crate) fn new(catalog_path: PathBuf, error: String) -> Self {
        let catalog_path = catalog_flow::absolute(&catalog_path).unwrap_or(catalog_path);
        let (backups, restore_error) = match rpe_catalog::list_backups(&catalog_path) {
            Ok(backups) => (backups, None),
            Err(error) => (Vec::new(), Some(format!("Couldn't list backups: {error}"))),
        };
        Self {
            page: Page::Notice,
            create_error: None,
            upgrade: crate::catalog_upgrade::Notice::inspect(&catalog_path),
            catalog_path,
            error,
            backups,
            restore_error,
            confirm: None,
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) -> RecoveryOutcome {
        let ctx = ui.ctx().clone();
        let mut outcome = RecoveryOutcome::None;
        let mut surface = egui::CentralPanel::default();
        if v2::enabled(&ctx) {
            surface = surface.frame(v2::workspace_frame(&ctx));
        }
        surface.show_inside(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().text(
                rect.left_top() + egui::vec2(24., 40.),
                egui::Align2::LEFT_CENTER,
                "Library",
                egui::TextStyle::Heading.resolve(ui.style()),
                ui.visuals().strong_text_color(),
            );
            if self.page == Page::Workspace {
                ui.vertical_centered(|ui| {
                    ui.add_space((rect.height() * 0.5 - 85.).max(62.));
                    ui.spacing_mut().interact_size.y = 34.;
                    if ui.button("Open catalog…").clicked() {
                        outcome = self.pick(false);
                    }
                    if ui.button("New catalog…").clicked() {
                        outcome = self.pick(true);
                    }
                    if ui.button("Recovery options").clicked() {
                        self.page = Page::Notice;
                    }
                    if ui.button("Quit").clicked() {
                        outcome = RecoveryOutcome::Quit;
                    }
                });
            }
        });
        match self.page {
            Page::Workspace => {}
            Page::Notice => {
                if dialog(&ctx, TITLE, |ui| {
                    if let Some(notice) = &mut self.upgrade {
                        notice.show(ui, true);
                    } else {
                        ui.label(&self.error);
                        if ui.button("Retry").clicked() {
                            let path = self.catalog_path.clone();
                            outcome = self.open(path, false);
                        }
                    }
                    if let Some(e) = &self.create_error {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Open another catalog…").clicked() {
                            outcome = self.pick(false);
                        }
                        if ui.button("New catalog…").clicked() {
                            outcome = self.pick(true);
                        }
                        if (!self.backups.is_empty() || self.restore_error.is_some())
                            && ui.button("Backups").clicked()
                        {
                            self.page = Page::Backups;
                        }
                    });
                }) {
                    self.page = Page::Workspace;
                }
            }
            Page::Backups => outcome = self.backup_dialog(&ctx),
        }
        outcome
    }

    fn pick(&mut self, create: bool) -> RecoveryOutcome {
        let Some(path) = platform::pick_catalog(create) else {
            return RecoveryOutcome::None;
        };
        self.open(path, create)
    }

    fn open(&mut self, path: PathBuf, create: bool) -> RecoveryOutcome {
        let result = if create {
            rpe_catalog::management::create_catalog(&path).map_err(|e| e.to_string())
        } else {
            catalog_lifecycle::open_path(&path, false)
        };
        match result {
            Ok((cat, _)) => RecoveryOutcome::Recovered(cat),
            Err(error) => {
                if create {
                    self.create_error = Some(error);
                    self.page = Page::Notice;
                } else {
                    *self = Self::new(path, error);
                }
                RecoveryOutcome::None
            }
        }
    }

    fn backup_dialog(&mut self, ctx: &egui::Context) -> RecoveryOutcome {
        let mut outcome = RecoveryOutcome::None;
        let mut back = false;
        let copying = self.upgrade.is_some();
        if let Some(backup) = self.confirm.clone() {
            let close = dialog(ctx, "Restore backup?", |ui| {
                let date = backup.created_at_display();
                ui.label(format!("Restore the backup from {date}? You’ll lose later changes. Spiteroom will keep a copy of the current catalog."));
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.confirm = None;
                    }
                    if ui.button(v2::destructive(ui, "Restore")).clicked() {
                        match restore_and_reopen(&self.catalog_path, &backup.path) {
                            Ok(cat) => outcome = RecoveryOutcome::Recovered(cat),
                            Err(e) => self.restore_error = Some(e),
                        }
                        self.confirm = None;
                    }
                });
            });
            if close {
                self.confirm = None;
            }
            return outcome;
        }
        let close = dialog(ctx, "Catalog backups", |ui| {
            if copying {
                ui.label("Open a backup as a separate catalog. Your original will stay in place.");
            }
            if let Some(e) = &self.restore_error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            egui::ScrollArea::vertical()
                .id_salt("backup list")
                .max_height((ctx.content_rect().height() - 285.).clamp(72., 320.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for backup in &self.backups {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(backup.created_at_display())
                                .on_hover_text(backup.path.display().to_string());
                            ui.weak(backup.reason.as_str());
                            if copying {
                                if ui.button("Open a copy").clicked() {
                                    match open_copy(&self.catalog_path, &backup.path) {
                                        Ok(cat) => outcome = RecoveryOutcome::Recovered(cat),
                                        Err(e) => self.restore_error = Some(e),
                                    }
                                }
                            } else if ui.button("Restore…").clicked() {
                                self.confirm = Some(backup.clone());
                            }
                        });
                    }
                });
            back = ui.button("Back").clicked();
        });
        if close || back {
            self.page = Page::Notice;
        }
        outcome
    }
}

/// Restore `catalog_path` from `backup_path` and reopen it, folding both
/// steps' errors into one message for the recovery screen to display.
pub(crate) fn restore_and_reopen(
    catalog_path: &Path,
    backup_path: &Path,
) -> Result<Catalog, String> {
    rpe_catalog::management::validate(backup_path)
        .map_err(|e| format!("backup validation failed: {e}"))?;
    let preserved = rpe_catalog::restore_backup(catalog_path, backup_path)
        .map_err(|e| format!("restore failed: {e}"))?;
    rpe_catalog::management::open_existing(catalog_path)
        .map(|(catalog, _)| catalog)
        .map_err(|e| {
            format!(
                "Restored catalog couldn't reopen: {e}. Previous database preserved at {}",
                preserved.display()
            )
        })
}

/// Future catalogs stay in place, even if the user opens an older backup.
pub(crate) fn open_copy(original: &Path, backup: &Path) -> Result<Catalog, String> {
    rpe_catalog::management::validate(backup).map_err(|_| {
        "This backup can’t be opened with this build. Try an earlier backup.".to_owned()
    })?;
    let name = original.file_stem().unwrap_or_default().to_string_lossy();
    let copy = original.with_file_name(format!(
        "{name} recovered {}.rpedb",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%6f")
    ));
    let mut src = std::fs::File::open(backup).map_err(|e| e.to_string())?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy)
        .map_err(|e| e.to_string())?;
    let written = std::io::copy(&mut src, &mut out).and_then(|_| out.sync_all());
    drop(out);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&copy);
        return Err(format!("Couldn’t copy the backup. {e}"));
    }
    catalog_lifecycle::open_path(&copy, false).map(|(cat, _)| cat)
}
