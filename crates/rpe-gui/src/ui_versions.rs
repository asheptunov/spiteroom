//! `impl RpeApp` methods for the Versions/History/Snapshots sidebar controls.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
#[path = "ui_versions_thumbs.rs"]
mod thumbs;

fn action(ui: &mut egui::Ui, label: &str, glyph: &str) -> egui::Response {
    if crate::v2::enabled(ui.ctx()) {
        crate::v2::icon(ui, label, glyph)
    } else {
        ui.button(label)
    }
}

impl RpeApp {
    /// The version picker (Primary + alternatives, #276) followed by the
    /// active version's durable History or named Snapshots.
    pub(crate) fn versions_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        self.version_picker_controls(ui);

        ui.separator();
        if crate::v2::enabled(ui.ctx()) {
            if let Some(tab) = crate::v2::segment(
                ui,
                ui.id().with("versions tabs"),
                self.versions_view,
                &[
                    (VersionsView::History, "History"),
                    (VersionsView::Snapshots, "Snapshots"),
                ],
            ) {
                self.versions_view = tab;
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(self.versions_view == VersionsView::History, "History")
                    .clicked()
                {
                    self.versions_view = VersionsView::History;
                }
                if ui
                    .selectable_label(self.versions_view == VersionsView::Snapshots, "Snapshots")
                    .clicked()
                {
                    self.versions_view = VersionsView::Snapshots;
                }
            });
        }
        match self.versions_view {
            VersionsView::History => self.history_versions_controls(ui),
            VersionsView::Snapshots => self.snapshot_versions_controls(ui),
        }
    }

    /// Draw the Primary + alternatives list: name, a Primary/alternative role
    /// indicator kept separate from the (editable) name, which one is active,
    /// and Create/Rename/Delete actions (#276). Selecting a non-active row,
    /// creating, or deleting all resolve Crop/Mask and re-sync the same way a
    /// photo switch does — see [`Self::select_version`]/[`Self::
    /// create_version`]/[`Self::delete_version`].
    fn version_picker_controls(&mut self, ui: &mut egui::Ui) {
        // Only the small per-row bits the loop actually needs are cloned —
        // not the full `Vec<DevelopVersion>` (each carrying a complete
        // `DevelopSettings` payload), which a plain `.clone()` here would
        // copy every frame the Versions panel is open for no reason: nothing
        // in the loop body reads `version.develop`. `active_name` is
        // collected from the same single pass instead of a separate `.find`
        // scan over the list beforehand.
        let mut active_name = None;
        let rows: Vec<(DevelopVersionId, String, bool)> = self
            .develop
            .develop_versions
            .iter()
            .map(|v| {
                if Some(v.id) == self.develop.working_version {
                    active_name = Some(v.name.clone());
                }
                (v.id, v.name.clone(), v.is_primary)
            })
            .collect();
        let gallery = crate::v2::enabled(ui.ctx());
        let mut create = false;
        if gallery {
            ui.horizontal(|ui| {
                ui.strong("Versions");
                if action(ui, "Create version", "plus").clicked() {
                    create = true;
                }
            });
            ui.small("Each version keeps its own edits and snapshots.");
        } else {
            ui.heading(active_name.as_deref().unwrap_or("Develop version"));
        }

        let mut select = None;
        let mut delete = None;
        let mut begin_rename = None;
        let mut save_rename = None;
        let mut cancel_rename = None;
        for (index, (version_id, name, is_primary)) in rows.iter().enumerate() {
            let version_id = *version_id;
            let is_primary = *is_primary;
            let is_active = self.develop.working_version == Some(version_id);
            let role = if is_primary { "Primary" } else { "Alternative" };
            ui.horizontal_wrapped(|ui| {
                if gallery && thumbs::show(ui, self, index, false).clicked() && !is_active {
                    select = Some(version_id);
                }
                if self.develop.version_rename.is_renaming(version_id) {
                    ui.add(
                        egui::TextEdit::singleline(
                            self.develop.version_rename.buffer_for(version_id),
                        )
                        .id(egui::Id::new(("version-rename", version_id))),
                    );
                    if ui.button("Save").clicked() {
                        save_rename = Some(version_id);
                    }
                    if ui
                        .add(egui::Button::new("Cancel").stroke((1., egui::Color32::LIGHT_RED)))
                        .clicked()
                    {
                        cancel_rename = Some(());
                    }
                } else if gallery {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 84.).max(60.));
                        if ui
                            .add(egui::Button::selectable(is_active, name).truncate())
                            .on_hover_text(name)
                            .clicked()
                            && !is_active
                        {
                            select = Some(version_id);
                        }
                        ui.small(if is_active {
                            format!("{role} · Active")
                        } else {
                            role.to_owned()
                        });
                    });
                    if action(ui, &format!("Rename  ({name})"), "pencil").clicked() {
                        begin_rename = Some((version_id, name.clone()));
                    }
                    if !is_primary && action(ui, &format!("Delete  ({name})"), "trash").clicked() {
                        delete = Some(version_id);
                    }
                } else {
                    if ui
                        .selectable_label(is_active, name)
                        .on_hover_text("Select this Develop version")
                        .clicked()
                        && !is_active
                    {
                        select = Some(version_id);
                    }
                    // The role indicator is a separate label from the
                    // (editable) name — renaming an alternative never makes
                    // it look Primary, and vice versa.
                    ui.small(role);
                    if is_active {
                        ui.small("Active");
                    }
                    if ui.button(format!("Rename  ({name})")).clicked() {
                        begin_rename = Some((version_id, name.clone()));
                    }
                    let delete_enabled = !is_primary;
                    if ui
                        .add_enabled(
                            delete_enabled,
                            egui::Button::new(format!("Delete  ({name})")),
                        )
                        .on_hover_text(if delete_enabled {
                            "Delete this Develop version"
                        } else {
                            "The Primary Develop version can't be deleted"
                        })
                        .clicked()
                    {
                        delete = Some(version_id);
                    }
                }
            });
        }

        if create || (!gallery && ui.button("Create version").clicked()) {
            self.create_version();
        }
        if !gallery {
            ui.small(format!("{} version(s) total", rows.len()));
        }

        if let Some(version_id) = select {
            self.select_version(version_id);
        }
        if let Some((version_id, name)) = begin_rename {
            self.begin_rename_version(version_id, &name);
        }
        if let Some(version_id) = save_rename {
            self.rename_version(version_id);
        }
        if cancel_rename.is_some() {
            self.develop.version_rename.cancel();
        }
        if let Some(version_id) = delete {
            self.delete_version(version_id);
        }
    }

    fn snapshot_create_controls(&mut self, ui: &mut egui::Ui, source: SnapshotSource) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.snapshot_name_input)
                    .desired_width((ui.available_width() - 54.).max(72.))
                    .hint_text("Snapshot name"),
            );
            if action(ui, "Create snapshot", "plus").clicked() {
                self.create_develop_snapshot(source);
            }
        });
    }

    fn history_versions_controls(&mut self, ui: &mut egui::Ui) {
        self.snapshot_create_controls(ui, SnapshotSource::Current);
        let create_selected = self.develop.selected_history.is_some()
            && ui.button("Save selected state as snapshot").clicked();

        let mut restore = None;
        // Only the per-row bits the loop actually needs are collected - not
        // the full `Vec<DevelopHistoryEntry>` (each carrying a complete
        // `DevelopSettings` payload), which the `.clone()` that used to sit
        // here copied every frame the History panel was open for no reason:
        // nothing in the loop body reads an entry's settings. Same technique
        // as `version_picker_controls`, whose comment explains it; it had to
        // be rediscovered here because the mitigation does not generalize.
        let rows: Vec<(DevelopHistoryId, String)> = self
            .develop
            .develop_history
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let timestamp = chrono::DateTime::parse_from_rfc3339(&entry.created_at)
                    .map(|value| {
                        value
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_else(|_| entry.created_at.clone());
                let current = index == 0;
                let label = if current {
                    format!("{}  ·  {timestamp}  ·  Current", entry.label)
                } else {
                    format!("{}  ·  {timestamp}", entry.label)
                };
                (entry.id, label)
            })
            .collect();
        for (entry_id, label) in &rows {
            let entry_id = *entry_id;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(self.develop.selected_history == Some(entry_id), label)
                    .on_hover_text("Select this History state")
                    .clicked()
                {
                    self.develop.selected_history = Some(entry_id);
                }
                if action(ui, &format!("Restore  ({label})"), "restore")
                    .on_hover_text("Restore this complete Develop state")
                    .clicked()
                {
                    restore = Some(entry_id);
                }
            });
        }

        if rows.is_empty() {
            ui.small("No History is available for this Develop version.");
        }
        if let Some(history_id) = self.develop.pending_restore {
            if ui.button("Retry restore").clicked() {
                restore = Some(history_id);
            }
        }
        if create_selected {
            if let Some(history_id) = self.develop.selected_history {
                self.create_develop_snapshot(SnapshotSource::History(history_id));
            }
        }
        if let Some(history_id) = restore {
            self.restore_history_entry(history_id);
        }
    }

    fn snapshot_versions_controls(&mut self, ui: &mut egui::Ui) {
        self.snapshot_create_controls(ui, SnapshotSource::Current);
        let mut restore = None;
        let mut delete = None;
        let mut begin_rename = None;
        // Per-row bits only, not the full `Vec<DevelopSnapshot>` (each
        // carrying a complete `DevelopSettings` payload) that the `.clone()`
        // here used to copy every frame the Snapshots panel was open: the loop
        // body reads only `id`/`name`/`created_at`. Same technique as
        // `version_picker_controls`, whose comment explains it; it had to be
        // rediscovered here because the mitigation does not generalize.
        let rows: Vec<(DevelopSnapshotId, String, String)> = self
            .develop
            .develop_snapshots
            .iter()
            .map(|snapshot| {
                let timestamp = chrono::DateTime::parse_from_rfc3339(&snapshot.created_at)
                    .map(|value| {
                        value
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_else(|_| snapshot.created_at.clone());
                (snapshot.id, snapshot.name.clone(), timestamp)
            })
            .collect();
        for (index, (snapshot_id, name, timestamp)) in rows.iter().enumerate() {
            let snapshot_id = *snapshot_id;
            ui.horizontal_wrapped(|ui| {
                let gallery = crate::v2::enabled(ui.ctx());
                if gallery
                    && thumbs::show(ui, self, index, true)
                        .on_hover_text("Restore snapshot")
                        .clicked()
                {
                    restore = Some(snapshot_id);
                }
                if self.develop.snapshot_rename.is_renaming(snapshot_id) {
                    ui.add(
                        egui::TextEdit::singleline(
                            self.develop.snapshot_rename.buffer_for(snapshot_id),
                        )
                        .id(egui::Id::new(("snapshot-rename", snapshot_id))),
                    );
                    if ui.button("Save").clicked() {
                        self.rename_develop_snapshot(snapshot_id);
                    }
                    if ui
                        .add(egui::Button::new("Cancel").stroke((1., egui::Color32::LIGHT_RED)))
                        .clicked()
                    {
                        self.develop.snapshot_rename.cancel();
                    }
                } else {
                    if gallery {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 123.).max(56.));
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(name);
                            ui.small(timestamp);
                        });
                    } else {
                        ui.label(name);
                        ui.small(timestamp);
                    }
                    if action(ui, &format!("Rename  ({name})"), "pencil").clicked() {
                        begin_rename = Some((snapshot_id, name.clone()));
                    }
                }
                if action(ui, &format!("Restore  ({name})"), "restore").clicked() {
                    restore = Some(snapshot_id);
                }
                if action(ui, &format!("Delete  ({name})"), "trash").clicked() {
                    delete = Some(snapshot_id);
                }
            });
        }

        if rows.is_empty() {
            ui.small("No Snapshots are available for this Develop version.");
        }
        if let Some((snapshot_id, name)) = begin_rename {
            self.develop.snapshot_rename.begin(snapshot_id, &name);
        }
        if let Some(snapshot_id) = restore {
            self.restore_snapshot_entry(snapshot_id);
        }
        if let Some(snapshot_id) = delete {
            self.delete_develop_snapshot(snapshot_id);
        }
    }
}
