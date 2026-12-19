//! `impl RpeApp` methods for asset lifecycle: cull, delete, copy, reveal and hide-folder.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Which assets a cull keystroke targets: the whole multi-selection when
    /// there is one, otherwise just the active photo. Keeps single-select
    /// behavior identical to before while letting a Shift/Cmd selection be
    /// rated or flagged in one keystroke.
    pub(crate) fn cull_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if sel.len() > 1 {
            sel.to_vec()
        } else {
            self.session.active_id().into_iter().collect()
        }
    }

    /// The photos a delete acts on: the whole multi-selection, or the active
    /// photo alone when nothing else is selected.
    fn delete_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if !sel.is_empty() {
            sel.to_vec()
        } else {
            self.session.active_id().into_iter().collect()
        }
    }

    /// Batch star rating with toggle semantics decided by the active (primary)
    /// photo: pressing the value it already has clears the whole selection to
    /// 0, otherwise every selected photo gets `stars` (Lightroom behavior).
    /// Returns the rating actually applied, for the caller's feedback toast.
    pub(crate) fn rate_selection(&mut self, stars: u8) -> u8 {
        let before = v2_library::capture(self);
        let anchor = self
            .session
            .active_id()
            .and_then(|id| self.asset(id))
            .map(|a| a.cull.rating)
            .unwrap_or(0);
        let new = if anchor == stars { 0 } else { stars };
        for id in self.cull_targets() {
            self.set_rating(id, new);
        }
        v2_library::record(self, before);
        new
    }

    /// Batch color label with the same anchor-toggle rule as [`Self::rate_selection`]
    /// (#411): pressing the label the active photo already carries clears the
    /// whole selection to [`ColorLabel::None`], any other label applies it.
    /// Independent of the star rating — neither field reads or writes the other.
    /// Returns the label actually applied, for the caller's feedback toast.
    pub(crate) fn label_selection(&mut self, label: ColorLabel) -> ColorLabel {
        let before = v2_library::capture(self);
        let anchor = self
            .session
            .active_id()
            .and_then(|id| self.asset(id))
            .map(|a| a.cull.label)
            .unwrap_or(ColorLabel::None);
        let new = if anchor == label {
            ColorLabel::None
        } else {
            label
        };
        for id in self.cull_targets() {
            self.set_label(id, new);
        }
        v2_library::record(self, before);
        new
    }

    /// Apply a flag to every selected photo (or the active one when there is no
    /// multi-selection).
    pub(crate) fn flag_selection(&mut self, flag: Flag) {
        let before = v2_library::capture(self);
        for id in self.cull_targets() {
            self.set_flag(id, flag);
        }
        v2_library::record(self, before);
    }

    /// Open the delete confirmation for the current selection. Library-only and
    /// a no-op when the prompt is already open or nothing is selected, so a
    /// stray Delete/Backspace mid-edit can't fire it. Develop's filmstrip
    /// context menu uses [`Self::open_delete_prompt_for`] explicitly instead.
    pub(crate) fn open_delete_prompt(&mut self) {
        if self.session.module() != Module::Library {
            return;
        }
        let ids = self.delete_targets();
        self.open_delete_prompt_for(ids);
    }

    /// The ids a thumbnail's right-click menu acts on: the whole selection
    /// when the clicked photo is part of it, otherwise just the clicked photo —
    /// so a right-click never disturbs an existing multi-selection (#229).
    /// Module-agnostic: it only reads the live selection, so the same
    /// resolution rule applies to the Library grid and the Develop filmstrip
    /// (#322).
    pub(crate) fn context_menu_targets(&self, id: AssetId) -> Vec<AssetId> {
        if self.session.is_selected(id) {
            self.session.selection().to_vec()
        } else {
            vec![id]
        }
    }

    /// Open the delete confirmation for an explicit set of ids (the right-click
    /// menu's target — the whole selection, or just the clicked photo when it
    /// isn't part of the selection; #229). A right-click can't spawn a second
    /// prompt or a destructive path of its own. Allowed from both Library and
    /// Develop (#322) — [`fixup_selection_after_delete`] and [`develop_view`]'s
    /// missing-active-photo fallback keep Develop's active photo and filmstrip
    /// selection valid after the removal either way.
    pub(crate) fn open_delete_prompt_for(&mut self, ids: Vec<AssetId>) {
        let module_allows = matches!(self.session.module(), Module::Library | Module::Develop);
        if self.overlays.delete_prompt.is_some() || !module_allows {
            return;
        }
        if !ids.is_empty() {
            self.overlays.delete_prompt = Some(DeletePrompt { ids });
        }
    }

    /// Copy the given photos' original files into `dir` (#229's right-click
    /// "Copy to folder…"). Never overwrites — [`unique_export_path`] suffixes
    /// name collisions, including two same-named files from different folders —
    /// and skips any source that isn't a reachable file (e.g. an unplugged
    /// external drive, mirroring [`delete_from_disk`]'s drive-safe behavior)
    /// rather than erroring. Reports the copied/skipped tally in the status
    /// line.
    pub(crate) fn copy_assets_to_folder(&mut self, ids: &[AssetId], dir: &Path) {
        let mut used = std::collections::HashSet::new();
        let mut copied = 0;
        let mut skipped = 0;
        for &id in ids {
            let Some(src) = self.asset(id).map(|a| a.path.clone()) else {
                continue;
            };
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|_| src.is_file());
            let Some(name) = name else {
                skipped += 1;
                continue;
            };
            let dest = unique_export_path(dir, &name, &mut used);
            match std::fs::copy(&src, &dest) {
                Ok(_) => copied += 1,
                Err(_) => skipped += 1,
            }
        }
        self.status = if skipped > 0 {
            format!("Copied {copied} file(s); skipped {skipped} (unreachable or unwritable)")
        } else {
            format!("Copied {copied} file(s) to {}", dir.display())
        };
    }

    /// Reveal one photo's original file in the system file browser (#229's
    /// right-click "Reveal" entry). Surfaces any failure in the status line.
    pub(crate) fn reveal_asset(&mut self, id: AssetId) {
        let Some(path) = self.asset(id).map(|a| a.path.clone()) else {
            return;
        };
        if let Err(e) = platform::reveal_path(&path) {
            self.status = e;
        }
    }

    /// Remove photos from the catalog only, leaving their files on disk.
    pub(crate) fn remove_from_catalog(&mut self, ids: &[AssetId]) {
        let mut removed = 0;
        for &id in ids {
            match self.session.catalog.remove_asset(id) {
                Ok(_) => removed += 1,
                Err(e) => self.status = format!("delete failed: {e}"),
            }
        }
        self.finish_delete(removed, 0, 0);
    }

    /// Delete photos from the catalog *and* move their files to the OS Trash
    /// (recoverable). A file is only trashed once no other catalogued asset
    /// references it, so deleting one frame of a roll never destroys the
    /// others' shared file. Files that aren't reachable — e.g. on an unplugged
    /// external drive — are skipped entirely (catalog entry kept) so a
    /// disconnected volume can never orphan the catalog; the user can reconnect
    /// and retry, or use Remove from Catalog.
    pub(crate) fn delete_from_disk(&mut self, ids: &[AssetId]) {
        let mut removed = 0;
        let mut trashed = 0;
        let mut skipped = 0;
        for &id in ids {
            let Some(path) = self.asset(id).map(|a| a.path.clone()) else {
                continue;
            };
            if !path.exists() {
                skipped += 1;
                continue;
            }
            match self.session.catalog.remove_asset(id) {
                Ok(info) => {
                    removed += 1;
                    if info.other_refs == 0 {
                        match move_to_trash(&info.path) {
                            Ok(()) => trashed += 1,
                            Err(e) => {
                                self.status =
                                    format!("couldn't Trash {}: {e}", info.path.display());
                            }
                        }
                    }
                }
                Err(e) => self.status = format!("delete failed: {e}"),
            }
        }
        self.finish_delete(removed, trashed, skipped);
    }

    /// Resync in-memory state after a delete and report the outcome.
    fn finish_delete(&mut self, removed: usize, trashed: usize, skipped: usize) {
        self.overlays.delete_prompt = None;
        if removed > 0 {
            self.reload_assets();
            self.review.photos_removed(&self.assets);
            self.fixup_selection_after_delete();
        }
        if removed == 0 && skipped == 0 {
            return;
        }
        let mut msg = format!("Removed {removed} photo(s) from the catalog");
        if trashed > 0 {
            msg += &format!("; moved {trashed} file(s) to the Trash");
        }
        if skipped > 0 {
            msg += &format!(
                "; skipped {skipped} on an unavailable location \
                 (reconnect the drive, or use Remove from Catalog)"
            );
        }
        self.status = msg;
    }

    /// After assets were removed, drop deleted ids from the selection and
    /// re-point the active photo at a surviving visible asset (or clear it).
    pub(crate) fn fixup_selection_after_delete(&mut self) {
        let visible = self.visible_asset_ids();
        let surviving: Vec<AssetId> = self
            .session
            .selection()
            .iter()
            .copied()
            .filter(|id| visible.contains(id))
            .collect();
        if !surviving.is_empty() {
            self.session.select(surviving);
        } else if let Some(first) = visible.first().copied() {
            self.session.set_active(first);
        } else {
            self.session.select(Vec::new());
        }
    }

    /// Confirmation modal for deleting the selected photos.
    pub(crate) fn delete_overlay_ui(&mut self, ctx: &egui::Context) {
        let n = match &self.overlays.delete_prompt {
            Some(p) => p.ids.len(),
            None => return,
        };

        let mut choice: Option<DeleteChoice> = None;
        let mut keep_open = true;
        if v2::enabled(ctx) {
            choice = ui_import_overlay::dialog::delete(ctx, n);
        } else {
            egui::Window::new("Delete photos")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .open(&mut keep_open)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Delete {n} selected photo{}?",
                        if n == 1 { "" } else { "s" }
                    ));
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "“Remove from Catalog” leaves the file on disk. \
                         “Delete from Disk” moves the file to the Trash (recoverable). \
                         Roll frames that share a file only delete the file once the last \
                         frame is removed; files on an unavailable drive are skipped.",
                        )
                        .weak(),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Remove from Catalog").clicked() {
                            choice = Some(DeleteChoice::CatalogOnly);
                        }
                        if ui.button("Delete from Disk").clicked() {
                            choice = Some(DeleteChoice::Disk);
                        }
                        if ui.button("Cancel").clicked() {
                            choice = Some(DeleteChoice::Cancel);
                        }
                    });
                });

            // Esc or the window's close button cancels.
            if !keep_open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                choice = choice.or(Some(DeleteChoice::Cancel));
            }
        }
        if let Some(choice) = choice {
            let ids = self
                .overlays
                .delete_prompt
                .take()
                .map(|p| p.ids)
                .unwrap_or_default();
            match choice {
                DeleteChoice::CatalogOnly => self.remove_from_catalog(&ids),
                DeleteChoice::Disk => self.delete_from_disk(&ids),
                DeleteChoice::Cancel => {}
            }
        }
    }
}
