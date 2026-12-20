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
            upgrade: crate::catalog_upgrade::Notice::inspect(&catalog_path),
            catalog_path,
            error,
            backups,
            restore_error,
            confirm: None,
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) -> RecoveryOutcome {
        let mut outcome = RecoveryOutcome::None;
        egui::ScrollArea::vertical().show(ui, |ui| {ui.vertical_centered(|ui| {
            ui.set_max_width(ui.available_width().min(680.));
            ui.add_space(24.0);
            branding::masthead(ui, 280.0);
            ui.add_space(16.0);
            if let Some(notice)=&mut self.upgrade{
                notice.show(ui);
                ui.add_space(12.);
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Retry").clicked() {
                    match catalog_lifecycle::open_path(&self.catalog_path, false) {
                        Ok((cat, _)) => outcome = RecoveryOutcome::Recovered(cat),
                        Err(e) => *self=Self::new(self.catalog_path.clone(),e),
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
                                Err(e) if !create && crate::catalog_upgrade::Notice::inspect(&path).is_some()=> *self=Self::new(path,e),
                                Err(e) => self.restore_error = Some(e),
                            }
                        }
                    }
                }
            });
            if self.upgrade.is_none(){
                ui.heading("Catalog couldn't be opened");
                ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
            }
            ui.weak(self.catalog_path.display().to_string());
            ui.add_space(16.0);

            if self.backups.is_empty() {
                ui.label("No backups were found next to this catalog.");
            } else {
                let guidance=if self.upgrade.is_some() {"Open a compatible backup as a separate catalog. The original will stay in place."}else{"Choose a backup to restore."};
ui.label(guidance);
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for backup in &self.backups {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} · {}",backup.reason.as_str(),backup.created_at_display())).on_hover_text(backup.path.display().to_string());
                                if self.upgrade.is_some(){
                                    if ui.button("Open a copy").clicked(){
                                        match open_copy(&self.catalog_path,&backup.path){
                                            Ok(cat)=>outcome=RecoveryOutcome::Recovered(cat),
                                            Err(e)=>self.restore_error=Some(e),
                                        }
                                    }
                                }else if ui.button("Restore from this backup").clicked() {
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
                if ui.button(crate::v2::destructive(ui,"Confirm restore")).clicked() {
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
        });});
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
