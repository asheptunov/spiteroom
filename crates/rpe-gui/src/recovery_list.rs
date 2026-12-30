//! Backup rows, with what each one holds.
use super::*;

use rpe_catalog::BackupSummary;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// Read off the UI thread: a large or network-hosted catalog can take a while.
#[derive(Default)]
pub(super) struct Summaries {
    found: HashMap<PathBuf, BackupSummary>,
    pending: Option<Receiver<(PathBuf, BackupSummary)>>,
}

impl Summaries {
    pub(super) fn update(&mut self, ctx: &egui::Context, backups: &[BackupInfo]) {
        while let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok((path, summary)) => {
                    self.found.insert(path, summary);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.pending = None,
            }
        }
        let missing: Vec<PathBuf> = backups
            .iter()
            .filter(|b| !self.found.contains_key(&b.path))
            .map(|b| b.path.clone())
            .collect();
        if missing.is_empty() {
            return;
        }
        let (send, receive) = channel();
        self.pending = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for path in missing {
                let summary = rpe_catalog::summarize_backup(&path);
                if send.send((path, summary)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn get(&self, backup: &BackupInfo) -> Option<BackupSummary> {
        self.found.get(&backup.path).copied()
    }
}

pub(super) fn describe(summary: Option<BackupSummary>) -> String {
    match summary {
        None => "Checking…".to_owned(),
        Some(BackupSummary::Readable { photos, format }) => {
            let photos = match photos {
                0 => "No photos".to_owned(),
                1 => "1 photo".to_owned(),
                n => format!("{n} photos"),
            };
            format!("{photos}, format {format}")
        }
        Some(BackupSummary::Newer) => format!("Needs a newer {}", crate::branding::APP_NAME),
        Some(BackupSummary::Unusable) => "Can’t be opened".to_owned(),
    }
}

/// Draws one backup and reports whether its button was chosen.
pub(super) fn row(
    ui: &mut egui::Ui,
    backup: &BackupInfo,
    summary: Option<BackupSummary>,
    action: &str,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(backup.created_at_display())
            .on_hover_text(backup.path.display().to_string());
        ui.weak(backup.reason.as_str());
    });
    let chosen = ui.horizontal_wrapped(|ui| {
        let clicked = restore::follow(ui.button(action)).clicked();
        let text = describe(summary);
        match summary {
            Some(BackupSummary::Newer | BackupSummary::Unusable) => {
                ui.colored_label(ui.visuals().error_fg_color, text)
            }
            _ => ui.label(text),
        };
        clicked
    });
    ui.separator();
    chosen.inner
}
