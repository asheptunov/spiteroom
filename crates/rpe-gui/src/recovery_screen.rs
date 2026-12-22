//! Startup recovery and confirmed backup restoration.
use super::*;

use crate::catalog_upgrade::{dialog, TITLE};

#[path = "recovery_list.rs"]
mod list;
#[path = "recovery_restore.rs"]
mod restore;
use list::Summaries;
use restore::{details, follow, Failure};
pub(crate) use restore::{open_copy, restore_and_reopen};

#[cfg(test)]
#[path = "recovery_screen_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Workspace,
    Notice,
    Backups,
}

/// Keep the workspace empty until a catalog opens successfully.
pub(crate) struct RecoveryScreen {
    page: Page,
    create_error: Option<Failure>,
    catalog_path: PathBuf,
    pub(crate) error: String,
    pub(crate) backups: Vec<BackupInfo>,
    restore_error: Option<Failure>,
    summaries: Summaries,
    confirm: Option<BackupInfo>,
    pub(crate) upgrade: Option<Box<crate::catalog_upgrade::Notice>>,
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
            Err(error) => {
                let failure = Failure::new("Couldn’t list backups.", error.to_string());
                (Vec::new(), Some(failure))
            }
        };
        Self {
            page: Page::Notice,
            create_error: None,
            upgrade: crate::catalog_upgrade::Notice::inspect(&catalog_path),
            catalog_path,
            error,
            backups,
            restore_error,
            summaries: Summaries::default(),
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
                    if follow(ui.button("New catalog…")).clicked() {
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
                if dialog(&ctx, TITLE, |ui| outcome = self.notice(ui)) {
                    self.page = Page::Workspace;
                }
            }
            Page::Backups => outcome = self.backup_dialog(&ctx),
        }
        outcome
    }

    /// The explanation and every action come before the error text, so a long
    /// error never pushes them out of a small window.
    fn notice(&mut self, ui: &mut egui::Ui) -> RecoveryOutcome {
        let mut outcome = RecoveryOutcome::None;
        let upgrading = self.upgrade.is_some();
        if let Some(notice) = &mut self.upgrade {
            notice.show(ui, true);
        }
        if let Some(failure) = &self.create_error {
            ui.colored_label(ui.visuals().error_fg_color, failure.summary);
        } else if !upgrading {
            ui.label(if self.backups.is_empty() {
                "Spiteroom couldn’t open this catalog."
            } else {
                "Spiteroom couldn’t open this catalog. Try again or restore a backup."
            });
        }
        ui.horizontal_wrapped(|ui| {
            if !upgrading && follow(ui.button("Retry")).clicked() {
                let path = self.catalog_path.clone();
                outcome = self.open(path, false);
            }
            if follow(ui.button("Open another catalog…")).clicked() {
                outcome = self.pick(false);
            }
            if follow(ui.button("New catalog…")).clicked() {
                outcome = self.pick(true);
            }
            if (!self.backups.is_empty() || self.restore_error.is_some())
                && follow(ui.button("Backups")).clicked()
            {
                self.page = Page::Backups;
            }
        });
        match &self.create_error {
            Some(failure) => details(ui, &failure.detail),
            None if !upgrading => details(ui, &self.error),
            None => {}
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
                    let summary = "Couldn’t create that catalog. Try another location.";
                    self.create_error = Some(Failure::new(summary, error));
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
        self.summaries.update(ctx, &self.backups);
        if let Some(backup) = self.confirm.clone() {
            let close = dialog(ctx, "Restore backup?", |ui| {
                let date = backup.created_at_display();
                ui.label(format!(
                    "Restore the backup from {date}? You’ll lose later changes. \
                     Spiteroom will keep a copy of the current catalog."
                ));
                let summary = self.summaries.get(&backup);
                ui.strong(format!("This backup: {}", list::describe(summary)));
                ui.horizontal(|ui| {
                    if follow(ui.button("Cancel")).clicked() {
                        self.confirm = None;
                    }
                    if follow(ui.button(v2::destructive(ui, "Restore"))).clicked() {
                        match restore_and_reopen(&self.catalog_path, &backup.path) {
                            Ok(cat) => outcome = RecoveryOutcome::Recovered(cat),
                            Err(e) => self.failed(e),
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
            back = follow(ui.button("Back")).clicked();
            if copying {
                ui.label("Open a backup as a separate catalog.");
            }
            if let Some(failure) = &self.restore_error {
                ui.colored_label(ui.visuals().error_fg_color, failure.summary);
            }
            let action = if copying { "Open a copy" } else { "Restore…" };
            let mut chosen = None;
            for backup in &self.backups {
                ui.push_id(&backup.path, |ui| {
                    if list::row(ui, backup, self.summaries.get(backup), action) {
                        chosen = Some(backup.clone());
                    }
                });
            }
            if let Some(failure) = &self.restore_error {
                details(ui, &failure.detail);
            }
            match chosen {
                Some(backup) if copying => match open_copy(&self.catalog_path, &backup.path) {
                    Ok(cat) => outcome = RecoveryOutcome::Recovered(cat),
                    Err(e) => self.failed(e),
                },
                Some(backup) => self.confirm = Some(backup),
                None => {}
            }
        });
        if close || back {
            self.page = Page::Notice;
        }
        outcome
    }

    /// Keep the list on screen, including any backup the attempt just made.
    fn failed(&mut self, failure: Failure) {
        if let Ok(backups) = rpe_catalog::list_backups(&self.catalog_path) {
            self.backups = backups;
        }
        self.restore_error = Some(failure);
    }
}
