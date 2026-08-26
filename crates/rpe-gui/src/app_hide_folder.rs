//! `impl RpeApp` methods for hiding and restoring catalog folders (#231).
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Open the "Remove folder from catalog" confirmation for a folder row
    /// (issue #231's non-destructive alternative to Delete). A no-op if the
    /// folder is currently empty or a prompt is already open, mirroring
    /// [`Self::open_delete_prompt_for`]'s guards.
    pub(crate) fn open_hide_folder_prompt(
        &mut self,
        filter: rpe_catalog::FolderFilter,
        label: String,
    ) {
        if self.overlays.hide_folder_prompt.is_some() {
            return;
        }
        let ids: Vec<AssetId> = self
            .assets
            .iter()
            .filter(|a| filter.matches(a))
            .map(|a| a.id)
            .collect();
        if !ids.is_empty() {
            self.overlays.hide_folder_prompt = Some(HideFolderPrompt { filter, label, ids });
        }
    }

    /// Hide a folder's assets from the library (issue #231): rows and
    /// `develop` state are untouched, and original files are never read or
    /// written — only [`rpe_catalog::Catalog::all_assets`] stops listing
    /// them. If the hidden folder was the active Library filter, clear it
    /// (the folder disappears from the sidebar, so nothing is left to filter
    /// by).
    fn hide_folder(&mut self, prompt: HideFolderPrompt) {
        let n = match self.session.catalog.hide_assets(&prompt.ids) {
            Ok(n) => n,
            Err(e) => {
                self.status = format!("couldn't remove folder from catalog: {e}");
                return;
            }
        };
        if self.browse.library_filter() == Some(&LibraryFilter::Folder(prompt.filter)) {
            self.browse.set_library_filter(None);
        }
        self.reload_assets();
        self.fixup_selection_after_delete();
        self.status = format!(
            "Removed “{}” from the catalog ({n} photo{}); restore it from Hidden in the sidebar",
            prompt.label,
            if n == 1 { "" } else { "s" }
        );
    }

    /// Restore every hidden asset under `filter` (issue #231's "Hidden"
    /// sidebar section) — the paired undo for [`Self::hide_folder`].
    pub(crate) fn restore_hidden_folder(&mut self, filter: rpe_catalog::FolderFilter) {
        let ids: Vec<AssetId> = self
            .hidden_assets
            .iter()
            .filter(|a| filter.matches(a))
            .map(|a| a.id)
            .collect();
        match self.session.catalog.unhide_assets(&ids) {
            Ok(n) => {
                self.reload_assets();
                self.status = format!(
                    "Restored {n} photo{} to the catalog",
                    if n == 1 { "" } else { "s" }
                );
            }
            Err(e) => self.status = format!("couldn't restore folder: {e}"),
        }
    }

    /// Confirmation modal for removing a folder from the catalog (#231).
    pub(crate) fn hide_folder_overlay_ui(&mut self, ctx: &egui::Context) {
        let label = match &self.overlays.hide_folder_prompt {
            Some(p) => p.label.clone(),
            None => return,
        };
        let n = self
            .overlays
            .hide_folder_prompt
            .as_ref()
            .expect("checked above")
            .ids
            .len();

        let mut confirmed = false;
        let mut cancelled = false;
        let mut keep_open = true;
        egui::Window::new("Remove folder from catalog")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Remove “{label}” ({n} photo{}) from the catalog?",
                    if n == 1 { "" } else { "s" }
                ));
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(
                        "This only hides the folder from the library — develop edits are \
                         kept and original files are never touched. Restore it anytime from \
                         Hidden in the sidebar, or re-import the folder to bring it back.",
                    )
                    .weak(),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Remove from Catalog").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });

        if !keep_open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancelled = true;
        }
        if confirmed {
            if let Some(prompt) = self.overlays.hide_folder_prompt.take() {
                self.hide_folder(prompt);
            }
        } else if cancelled {
            self.overlays.hide_folder_prompt = None;
        }
    }
}
