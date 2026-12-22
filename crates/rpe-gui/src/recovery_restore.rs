//! Opening a backup from the recovery screen, and explaining failures.
use super::*;

/// A short explanation for the screen, with the full error kept for details.
#[derive(Debug, Clone)]
pub(crate) struct Failure {
    pub(crate) summary: &'static str,
    pub(crate) detail: String,
}

impl Failure {
    pub(crate) fn new(summary: &'static str, detail: String) -> Self {
        Self { summary, detail }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// Scroll a control into view when Tab reaches it; egui leaves it off screen.
pub(super) fn follow(response: egui::Response) -> egui::Response {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

/// The full error, closed until asked for. Draw it below every action.
pub(super) fn details(ui: &mut egui::Ui, detail: &str) {
    let section = egui::CollapsingHeader::new("Error details")
        .id_salt("recovery error")
        .show(ui, |ui| {
            if follow(ui.button("Copy error")).clicked() {
                ui.ctx().copy_text(detail.to_owned());
            }
            ui.add(egui::Label::new(egui::RichText::new(detail).monospace()).wrap());
        });
    follow(section.header_response);
}

/// Restore `catalog_path` from `backup_path` and reopen it.
pub(crate) fn restore_and_reopen(
    catalog_path: &Path,
    backup_path: &Path,
) -> Result<Catalog, Failure> {
    let existed = catalog_path.exists();
    rpe_catalog::management::validate(backup_path).map_err(|e| {
        Failure::new(
            "That backup can’t be opened. Your catalog wasn’t changed. Try another backup.",
            format!("backup validation failed: {e}"),
        )
    })?;
    let preserved = rpe_catalog::restore_backup(catalog_path, backup_path).map_err(|e| {
        Failure::new(
            if existed {
                "Couldn’t restore that backup. Your previous catalog file was kept. \
                 Try another backup."
            } else {
                "Couldn’t restore that backup. Try another backup."
            },
            format!("restore failed: {e}"),
        )
    })?;
    rpe_catalog::management::open_existing(catalog_path)
        .map(|(catalog, _)| catalog)
        .map_err(|e| {
            Failure::new(
                if existed {
                    "The restored backup couldn’t be opened. Your previous catalog file was \
                     kept. Try another backup."
                } else {
                    "The restored backup couldn’t be opened. Try another backup."
                },
                format!(
                    "Restored catalog couldn't reopen: {e}. Previous database preserved at {}",
                    preserved.display()
                ),
            )
        })
}

/// Future catalogs stay in place, even if the user opens an older backup.
pub(crate) fn open_copy(original: &Path, backup: &Path) -> Result<Catalog, Failure> {
    let failed = |detail| {
        Failure::new(
            "Couldn’t open that backup. Your catalog wasn’t changed. Try an earlier one.",
            detail,
        )
    };
    rpe_catalog::management::validate(backup)
        .map_err(|e| failed(format!("This backup can’t be opened with this build: {e}")))?;
    let name = original.file_stem().unwrap_or_default().to_string_lossy();
    let copy = original.with_file_name(format!(
        "{name} recovered {}.rpedb",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%6f")
    ));
    let mut src = std::fs::File::open(backup).map_err(|e| failed(e.to_string()))?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy)
        .map_err(|e| failed(e.to_string()))?;
    let written = std::io::copy(&mut src, &mut out).and_then(|_| out.sync_all());
    drop(out);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&copy);
        return Err(failed(format!("Couldn’t copy the backup. {e}")));
    }
    catalog_lifecycle::open_path(&copy, false)
        .map(|(cat, _)| cat)
        .map_err(failed)
}
