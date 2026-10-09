//! Startup recovery and confirmed backup restoration.
use super::*;

/// Shown in place of the normal app when the catalog fails to open. Lists
/// known backups (read directly off disk — no open catalog is needed) and
/// offers to restore one and retry.
pub(crate) struct RecoveryScreen {
    catalog_path: PathBuf,
    pub(crate) error: String,
    pub(crate) backups: Vec<BackupInfo>,
    restore_error: Option<String>,
    confirm: Option<BackupInfo>,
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
            catalog_path,
            error,
            backups,
            restore_error,
            confirm: None,
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) -> RecoveryOutcome {
        let mut outcome = RecoveryOutcome::None;
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            branding::masthead(ui, 280.0);
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if ui.button("Retry").clicked() {
                    match catalog_lifecycle::open_path(&self.catalog_path, false) {
                        Ok((cat, _)) => outcome = RecoveryOutcome::Recovered(cat),
                        Err(e) => self.restore_error = Some(e),
                    }
                }
                for label in ["Locate Catalog…", "Open Another…", "New Catalog…"] {
                    if ui.button(label).clicked() {
                        let create = label == "New Catalog…";
                        if let Some(path) = platform::pick_catalog(create) {
                            let result = if create { rpe_catalog::management::create_catalog(&path).map_err(|e| e.to_string()) }
                                else { catalog_lifecycle::open_path(&path, false) };
                            match result {
                                Ok((cat, _)) => outcome = RecoveryOutcome::Recovered(cat),
                                Err(e) => self.restore_error = Some(e),
                            }
                        }
                    }
                }
            });
            ui.heading("Catalog couldn't be opened");
            ui.label(format!("Path: {}", self.catalog_path.display()));
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
            ui.add_space(16.0);

            if self.backups.is_empty() {
                ui.label("No backups were found next to this catalog.");
            } else {
                ui.label("Restore from a backup (newest first):");
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for backup in &self.backups {
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "{:<12} {}  {}",
                                    backup.reason.as_str(),
                                    backup.created_at_display(),
                                    backup.path.display()
                                ));
                                if ui.button("Restore from this backup").clicked() {
                                    self.confirm = Some(backup.clone());
                                }
                            });
                        }
                    });
            }

            if let Some(err) = &self.restore_error {
                ui.add_space(8.0);
                ui.colored_label(egui::Color32::LIGHT_RED, err);
            }
            if let Some(backup) = self.confirm.clone() {
                ui.label(format!("Restore backup from {} to {}? Later changes will be replaced; the current database will be preserved.", backup.created_at_display(), self.catalog_path.display()));
                if ui.button("Confirm restore").clicked() {
                    match restore_and_reopen(&self.catalog_path, &backup.path) {
                        Ok(cat) => outcome = RecoveryOutcome::Recovered(cat),
                        Err(msg) => self.restore_error = Some(msg),
                    }
                    self.confirm = None;
                }
                if ui.button("Cancel restore").clicked() { self.confirm = None; }
            }

            ui.add_space(16.0);
            if ui.button("Quit").clicked() {
                outcome = RecoveryOutcome::Quit;
            }
        });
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
