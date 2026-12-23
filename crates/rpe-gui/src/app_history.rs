//! `impl RpeApp` methods for undo/redo history and Develop snapshots.
//!
//! A `#[path]` sibling of `main.rs` (see #386): the block lives in its own file
//! to keep `main.rs` and any single `impl RpeApp` block under the architecture
//! budgets, while staying in the same compilation unit with the same privacy.

use super::*;

// The asset may have been relinked or the profile removed since the edit.
// Never prevent clearing a broken profile or undoing unrelated adjustments.
fn profile_error(app: &RpeApp, next: &DevelopSettings) -> Option<String> {
    if app.develop.working().profile == next.profile {
        return None;
    }
    crate::ui_dcp::check(app, app.develop.working_id?, next).err()
}

impl RpeApp {
    /// Commit a settled edit once the user stops dragging (no pointer held).
    pub(crate) fn record_history(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.pointer.any_down()) {
            self.commit_edit();
        }
    }

    pub(crate) fn undo(&mut self) {
        let Some(previous) = self.develop.history.undo.last().cloned() else {
            return;
        };
        if let Some(error) = profile_error(self, &previous) {
            self.status = error;
            return;
        }
        let current = self.develop.working().clone();
        self.develop
            .replace_working(previous.clone(), &mut self.canvas);
        self.develop.history.pending_action = DevelopAction::Undo;
        if self.persist_working(DevelopAction::Undo) {
            self.develop.history.undo.pop();
            self.develop.history.redo.push(current);
            self.develop.history.settled = previous;
            self.develop.history.pending_action = DevelopAction::Auto;
        }
    }

    pub(crate) fn redo(&mut self) {
        let Some(next) = self.develop.history.redo.last().cloned() else {
            return;
        };
        if let Some(error) = profile_error(self, &next) {
            self.status = error;
            return;
        }
        let current = self.develop.working().clone();
        self.develop.replace_working(next.clone(), &mut self.canvas);
        self.develop.history.pending_action = DevelopAction::Redo;
        if self.persist_working(DevelopAction::Redo) {
            self.develop.history.redo.pop();
            self.develop.history.undo.push(current);
            self.develop.history.settled = next;
            self.develop.history.pending_action = DevelopAction::Auto;
        }
    }

    pub(crate) fn create_develop_snapshot(&mut self, source: SnapshotSource) {
        let Some(version_id) = self.develop.working_version else {
            self.status = "Couldn't create snapshot: no active Develop version.".to_string();
            return;
        };
        match self
            .session
            .catalog
            .create_snapshot(version_id, source, &self.snapshot_name_input)
        {
            Ok(snapshot) => {
                self.develop.develop_snapshots.insert(0, snapshot);
                self.snapshot_name_input.clear();
                self.status = "Develop snapshot created.".to_string();
            }
            Err(error) => {
                self.status = format!("Couldn't create Develop snapshot: {error}.");
            }
        }
    }

    pub(crate) fn rename_develop_snapshot(&mut self, snapshot_id: DevelopSnapshotId) {
        let Some(version_id) = self.develop.working_version else {
            return;
        };
        let previous_name = self
            .develop
            .develop_snapshots
            .iter()
            .find(|candidate| candidate.id == snapshot_id)
            .map(|snapshot| snapshot.name.clone());
        match self.session.catalog.rename_snapshot(
            version_id,
            snapshot_id,
            self.develop.snapshot_rename.buffer_for(snapshot_id),
        ) {
            Ok(snapshot) => {
                let changed = previous_name.as_deref() != Some(snapshot.name.as_str());
                if let Some(existing) = self
                    .develop
                    .develop_snapshots
                    .iter_mut()
                    .find(|candidate| candidate.id == snapshot_id)
                {
                    *existing = snapshot;
                }
                self.develop.snapshot_rename.cancel();
                self.status = if changed {
                    "Develop snapshot renamed.".to_string()
                } else {
                    "Develop snapshot name unchanged.".to_string()
                };
            }
            Err(error) => {
                self.status = format!("Couldn't rename Develop snapshot: {error}.");
            }
        }
    }

    pub(crate) fn delete_develop_snapshot(&mut self, snapshot_id: DevelopSnapshotId) {
        let Some(version_id) = self.develop.working_version else {
            return;
        };
        match self
            .session
            .catalog
            .delete_snapshot(version_id, snapshot_id)
        {
            Ok(()) => {
                self.develop
                    .develop_snapshots
                    .retain(|snapshot| snapshot.id != snapshot_id);
                self.status = "Develop snapshot deleted.".to_string();
            }
            Err(error) => {
                self.status = format!("Couldn't delete Develop snapshot: {error}.");
            }
        }
    }

    /// Accept a saved History item only after the catalog transaction succeeds.
    pub(crate) fn accept_saved_edit(&mut self, entry: rpe_catalog::DevelopHistoryEntry) {
        let previous = self.develop.history.settled.clone();
        self.develop
            .replace_working(entry.develop.clone(), &mut self.canvas);
        if self.develop.working() != &previous {
            self.develop.history.undo.push(previous);
            self.develop.history.redo.clear();
        }
        self.develop.history.settled = self.develop.working().clone();
        self.develop.history.pending_action = DevelopAction::Auto;
        if let Some(asset_id) = self.develop.working_id {
            let working = self.develop.working().clone();
            if let Some(asset) = self.asset_mut(asset_id) {
                asset.develop = working;
            }
        }
        self.develop.develop_history.insert(0, entry.into());
    }

    pub(crate) fn restore_snapshot_entry(&mut self, snapshot_id: DevelopSnapshotId) {
        let Some(version_id) = self.develop.working_version else {
            self.status = "Couldn't restore snapshot: no active Develop version.".to_string();
            return;
        };
        if let Some(error) = self
            .develop
            .develop_snapshots
            .iter()
            .find(|entry| entry.id == snapshot_id)
            .and_then(|entry| profile_error(self, &entry.develop))
        {
            self.status = error;
            return;
        }
        match self
            .session
            .catalog
            .restore_snapshot(version_id, snapshot_id)
        {
            Ok(entry) => {
                self.accept_saved_edit(entry);
                self.status = "Develop snapshot restored.".to_string();
            }
            Err(error) => {
                self.status = format!(
                    "Couldn't restore Develop snapshot: {error}. Select it again to retry."
                );
            }
        }
    }

    /// Restore a complete historical snapshot and append a new restoration row.
    pub(crate) fn restore_history_entry(&mut self, history_id: DevelopHistoryId) {
        let Some(version_id) = self.develop.working_version else {
            self.status =
                "Couldn't restore Develop History: no active Develop version.".to_string();
            return;
        };
        // An unreadable step falls through to `restore_history`, which reports it.
        if let Some(error) =
            rpe_catalog::history_develop(&self.session.catalog, version_id, history_id)
                .ok()
                .and_then(|develop| profile_error(self, &develop))
        {
            self.status = error;
            return;
        }
        match self.session.catalog.restore_history(version_id, history_id) {
            Ok(entry) => {
                self.accept_saved_edit(entry);
                self.develop.pending_restore = None;
                self.status = "Develop History state restored.".to_string();
            }
            Err(error) => {
                self.develop.pending_restore = Some(history_id);
                self.status = format!(
                    "Couldn't restore Develop History: {error}. Select the entry again to retry."
                );
            }
        }
    }
}
