//! `impl RpeApp` methods for asset lifecycle: cull, delete, copy, reveal and hide-folder.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Which assets a cull keystroke targets: the selection, or the photo at
    /// the cursor when nothing is selected.
    pub(crate) fn cull_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if !sel.is_empty() {
            return sel.to_vec();
        }
        let visible = |id: &AssetId| {
            self.asset(*id).is_some_and(|a| {
                self.session.module() == Module::Develop
                    || self.browse.library_filter().is_none_or(|f| f.matches(a))
                        && self.browse.cull_filter().matches(a)
            })
        };
        self.session
            .cursor()
            .filter(visible)
            .or_else(|| self.session.active_id())
            .into_iter()
            .collect()
    }

    /// The photo that decides whether a repeated mark clears: the cursor's if
    /// it is a target, else the active one.
    pub(crate) fn mark_anchor(&self) -> Option<&Asset> {
        let targets = self.cull_targets();
        [self.session.cursor(), self.session.active_id()]
            .into_iter()
            .flatten()
            .find(|id| targets.contains(id))
            .or_else(|| targets.first().copied())
            .and_then(|id| self.asset(id))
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

    /// Batch star rating with toggle semantics decided by
    /// [`Self::mark_anchor`]: pressing the value it already has clears the whole selection to
    /// 0, otherwise every selected photo gets `stars` (Lightroom behavior).
    /// Returns the rating actually applied, for the caller's feedback toast.
    pub(crate) fn rate_selection(&mut self, stars: u8) -> u8 {
        let before = v2_library::capture(self);
        let anchor = self.mark_anchor().map(|a| a.cull.rating).unwrap_or(0);
        let new = if anchor == stars { 0 } else { stars };
        crate::bulk::save(self, |app| {
            for id in app.cull_targets() {
                app.set_rating(id, new);
            }
        });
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
            .mark_anchor()
            .map(|a| a.cull.label)
            .unwrap_or(ColorLabel::None);
        let new = if anchor == label {
            ColorLabel::None
        } else {
            label
        };
        crate::bulk::save(self, |app| {
            for id in app.cull_targets() {
                app.set_label(id, new);
            }
        });
        v2_library::record(self, before);
        new
    }

    /// Apply a flag to every selected photo (or the active one when there is no
    /// multi-selection).
    pub(crate) fn flag_selection(&mut self, flag: Flag) {
        let before = v2_library::capture(self);
        crate::bulk::save(self, |app| {
            for id in app.cull_targets() {
                app.set_flag(id, flag);
            }
        });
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
    /// "Copy to folder…"). Runs on a worker with progress and Cancel, and
    /// [`crate::copy_flow::pump`] reports what was and was not copied.
    pub(crate) fn copy_assets_to_folder(&mut self, ids: &[AssetId], dir: &Path) {
        if self.overlays.copy.is_busy() {
            self.status = "Photos are still copying. Try again when that is done".into();
            return;
        }
        if self.overlays.rename.is_busy() {
            self.status = crate::rename_flow::BUSY.into();
            return;
        }
        let paths = ids.iter().filter_map(|&id| self.asset(id));
        let files: Vec<_> = paths.map(|asset| asset.path.clone()).collect();
        self.status = format!("Copying {} file(s) to {}…", files.len(), dir.display());
        self.overlays.copy.start(files, dir);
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
        let mut report = rpe_catalog::DeletionReport::default();
        let mut failed = None;
        let saved = crate::bulk::save(self, |app| {
            for &id in ids {
                match app.session.catalog.remove_asset(id) {
                    Ok(_) => report.removed.push(id),
                    Err(e) => {
                        failed = Some(format!("delete failed: {e}"));
                        break;
                    }
                }
            }
        });
        if let Some(reason) = failed.filter(|_| saved) {
            self.status = reason;
        } else if saved {
            return self.finish_delete(Some(report));
        }
        self.finish_delete(None);
    }

    /// Delete photos from the catalog *and* move their files to the OS Trash.
    /// [`rpe_catalog::delete_from_disk`] holds the rules: shared, unreachable
    /// and changed files are left alone, and a photo stays in the catalog
    /// unless its file really reached the Trash. Runs on a worker, and
    /// [`Self::pump_deletion`] reports the outcome.
    pub(crate) fn delete_from_disk(&mut self, ctx: &egui::Context, ids: &[AssetId]) {
        // Each batch counts what it sends, so two at once could overfill the bin.
        if self.overlays.moving_originals() {
            self.status = format!(
                "Files are still moving to the {}. Try again when that is done",
                crate::originals_flow::TRASH
            );
            return;
        }
        if self.overlays.rename.is_busy() {
            self.status = crate::rename_flow::BUSY.into();
            return;
        }
        let trash = self.overlays.trash.clone();
        let deletion = &mut self.overlays.deletion;
        match deletion.start(&self.session.catalog, ids.to_vec(), ctx, trash) {
            Ok(()) => {
                self.status = format!("Deleting {} photo(s) from disk…", ids.len());
                self.pump_deletion();
            }
            Err(e) => self.status = format!("delete failed: {e}"),
        }
    }

    /// Fold a finished Delete from Disk into the app. A no-op otherwise.
    pub(crate) fn pump_deletion(&mut self) {
        match self.overlays.deletion.poll() {
            Some(Ok(report)) => self.finish_delete(Some(report)),
            Some(Err(reason)) => {
                self.finish_delete(None);
                self.status = reason;
            }
            None => {}
        }
    }

    /// Resync in-memory state after a delete and report the outcome.
    fn finish_delete(&mut self, report: Option<rpe_catalog::DeletionReport>) {
        // Work went on during a deletion from disk, so leave a selection that
        // it did not touch alone.
        let gone = |id: &AssetId| report.as_ref().is_none_or(|r| r.removed.contains(id));
        let affected =
            self.session.selection().iter().any(gone) || self.session.active_id().iter().any(gone);
        self.reload_assets();
        self.review.photos_removed(&self.assets);
        if affected {
            self.fixup_selection_after_delete();
        }
        // Another prompt may have opened meanwhile.
        if let Some(mut prompt) = self.overlays.delete_prompt.take() {
            prompt.ids.retain(|id| self.asset(*id).is_some());
            self.overlays.delete_prompt = Some(prompt).filter(|p| !p.ids.is_empty());
        }
        if let Some(report) = report {
            self.status = crate::originals_flow::deletion_status(&report);
        }
    }
    /// After assets were removed, drop deleted ids from the selection and
    /// re-point the active photo at a surviving visible asset (or clear it).
    pub(crate) fn fixup_selection_after_delete(&mut self) {
        let visible = self.visible_asset_ids();
        if v2_library::cursor::removed(self, &visible) {
            return;
        }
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
            let window = egui::Window::new("Delete photos")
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
                        egui::RichText::new(crate::ui_import_overlay::dialog::DELETE_HELP).weak(),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Remove from Catalog").clicked() {
                            choice = Some(DeleteChoice::CatalogOnly);
                        }
                        if crate::ui_originals::destructive(ui, "Delete from Disk") {
                            choice = Some(DeleteChoice::Disk);
                        }
                        if ui.button("Cancel").clicked() {
                            choice = Some(DeleteChoice::Cancel);
                        }
                    });
                });

            crate::v2_focus::hold(&window);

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
                DeleteChoice::Disk => self.delete_from_disk(ctx, &ids),
                DeleteChoice::Cancel => {}
            }
        }
    }
}
