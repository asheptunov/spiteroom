//! `impl RpeApp` methods for Develop version lifecycle: create, select, rename, delete, and the working-buffer sync.
//!
//! A `#[path]` sibling of `main.rs` (see #386): the block lives in its own file
//! to keep `main.rs` and any single `impl RpeApp` block under the architecture
//! budgets, while staying in the same compilation unit with the same privacy.

use super::*;

impl RpeApp {
    /// Ensure the edit buffer, active-version identity, and durable
    /// History/Snapshots/version list match the active asset's currently
    /// *selected* Develop version (Primary unless the user switched to an
    /// alternative, #276) — restoring per-photo version selection on a photo
    /// switch the same way it survives a file-backed catalog reopen.
    pub(crate) fn sync_working(&mut self) {
        crate::version_compare::reconcile(self);
        let active = self.session.active_id();
        if active != self.develop.working_id {
            // Nothing pending may be left behind with the old photo.
            self.commit_edit();
            // Resolve any canvas-owning session against the old photo first.
            self.set_develop_tool_mode(DevelopToolMode::Edit);
            let develop = active
                .and_then(|id| self.asset(id))
                .map(|a| a.develop.clone())
                .unwrap_or_default();
            self.develop.clear_for_photo_switch(active, develop);

            if let Some(id) = active {
                match self.session.catalog.active_develop_version(id) {
                    Ok(version) => self.load_version_state(id, version),
                    Err(error) => {
                        self.status = format!(
                            "Couldn't load the active Develop version: {error}. Switch photos to retry."
                        );
                    }
                }
            }

            // Zoom state is deliberately untouched here (#406): the mode,
            // level *and* anchor all carry over, Lightroom-style, so stepping
            // through a burst at 1:1 keeps comparing the same part of the
            // frame — the whole reason to cull zoomed. `PreviewZoom` holds the
            // anchor normalized and re-clamps it against the new photo's
            // geometry on the next `image_rect`, so a different aspect ratio
            // needs nothing from us. Clearing its cached frame here would look
            // tidier but would swallow a zoom hotkey pressed on this same
            // frame, since `ui` runs us before `handle_keys` and only paints
            // afterwards.
            self.develop.reset_edit_history();
        }
    }

    /// Load `version`'s Develop state as the working edit buffer for `asset_id`
    /// and refresh its durable History, Snapshots, and the asset's version
    /// list — the single hook for "the active Develop version changed
    /// underneath the editor" (#276), shared by a photo switch
    /// ([`Self::sync_working`]) and an explicit version switch/create/delete
    /// within the same photo ([`Self::select_version`],
    /// [`Self::create_version`], [`Self::delete_version`]). Does not touch
    /// `self.develop.history` (undo/redo) or the crop/mask session — callers that
    /// change the active version reset those themselves, since a photo switch
    /// and a same-photo version switch differ in what else must reset (a photo
    /// switch resets the edit history, a version switch's caller does that
    /// itself, for instance).
    pub(crate) fn load_version_state(&mut self, asset_id: AssetId, version: DevelopVersion) {
        self.develop
            .replace_working(version.develop, &mut self.canvas);
        self.develop.working_version = Some(version.id);
        match rpe_catalog::history_steps(&self.session.catalog, version.id) {
            Ok(history) => self.develop.develop_history = history,
            Err(error) => {
                self.status =
                    format!("Couldn't load Develop History: {error}. Switch photos to retry.");
            }
        }
        match self.session.catalog.develop_snapshots(version.id) {
            Ok(snapshots) => self.develop.develop_snapshots = snapshots,
            Err(error) => {
                self.status =
                    format!("Couldn't load Develop Snapshots: {error}. Switch photos to retry.");
            }
        }
        match self.session.catalog.develop_versions(asset_id) {
            Ok(versions) => self.develop.develop_versions = versions,
            Err(error) => {
                self.status =
                    format!("Couldn't load Develop versions: {error}. Switch photos to retry.");
            }
        }
        crate::version_compare::reconcile(self);
    }

    /// Resolve any canvas-owning Crop/Mask session and commit any settled but
    /// not-yet-persisted edit — the shared precondition for every action that
    /// changes which Develop version is active underneath the editor
    /// (switch/create/delete, #276), so a version transition never leaves an
    /// uncommitted crop/mask hanging or drops the user's latest tweak from a
    /// version `create` copy.
    ///
    /// This is the same resolution [`Self::set_develop_tool_mode`]'s
    /// `DevelopToolMode::Versions` arm performs on *entering* Versions mode;
    /// it's factored out here (rather than routed back through
    /// `set_develop_tool_mode`) because a version action can fire while
    /// already in Versions mode, where `set_develop_tool_mode(Versions)`
    /// would be a same-target transition and thus a confusing way to spell
    /// "resolve Crop/Mask again." Both call sites resolve to exactly
    /// `confirm_crop` + `exit_mask_mode`; if that resolution ever grows a
    /// third step, add it here — `set_develop_tool_mode`'s Versions arm calls
    /// this same function so the two can never drift apart.
    fn resolve_for_version_change(&mut self) {
        self.confirm_crop();
        self.exit_mask_mode();
        self.commit_edit();
    }

    /// Finish switching the active Develop version underneath the editor —
    /// the single hook for "a version action just committed" shared by
    /// [`Self::select_version`], [`Self::create_version`], and the
    /// active-version branch of [`Self::delete_version`] (#276): clear
    /// version-scoped UI selection state, load the new version's Develop
    /// state/History/Snapshots/version list, reset undo/redo, resync any open
    /// crop/mask session, and refresh the in-memory asset cache (so
    /// `export_settings_for`/the Library grid's version-count indicator for
    /// this asset don't read stale data if the user switches away before
    /// anything else would have refreshed it).
    pub(crate) fn finish_version_change(&mut self, asset_id: AssetId, version: DevelopVersion) {
        self.open_version(asset_id, version);
        self.reload_assets();
    }

    /// [`Self::finish_version_change`] when the photo list is up to date.
    pub(crate) fn open_version(&mut self, asset_id: AssetId, version: DevelopVersion) {
        crate::version_compare::close(self);
        self.develop.clear_version_selection();
        self.load_version_state(asset_id, version);
        self.develop.reset_edit_history();
    }

    /// Switch the active Develop version for the active asset (Versions mode
    /// picker, #276): resolve Crop/Mask, persist the selection, then re-sync
    /// `working`/`working_version`/History/Snapshots/undo-redo the same way a
    /// photo switch does.
    pub(crate) fn select_version(&mut self, version_id: DevelopVersionId) {
        let Some(asset_id) = self.develop.working_id else {
            return;
        };
        if self.develop.working_version == Some(version_id) {
            return; // already active — a picker click on the current row is a no-op
        }
        self.resolve_for_version_change();
        match self
            .session
            .catalog
            .select_develop_version(asset_id, version_id)
        {
            Ok(()) => match self.session.catalog.active_develop_version(asset_id) {
                Ok(version) => {
                    self.finish_version_change(asset_id, version);
                    self.status = "Switched Develop version.".to_string();
                }
                Err(error) => {
                    self.status = format!("Switched Develop version, but couldn't reload it: {error}. Switch photos to retry.");
                }
            },
            Err(error) => {
                self.status = format!("Couldn't switch Develop version: {error}.");
            }
        }
    }

    /// Create a new alternative Develop version from the active version's
    /// complete current state, then switch to it (#276). Resolves Crop/Mask
    /// and commits any settled-but-unpersisted edit first, so the copy always
    /// includes the user's latest tweak rather than a stale persisted state.
    pub(crate) fn create_version(&mut self) {
        let Some(asset_id) = self.develop.working_id else {
            return;
        };
        self.resolve_for_version_change();
        match self.session.catalog.create_develop_version(asset_id) {
            Ok(version) => {
                let name = version.name.clone();
                self.finish_version_change(asset_id, version);
                self.status = format!("Created Develop version \"{name}\".");
            }
            Err(error) => {
                self.status = format!("Couldn't create Develop version: {error}.");
            }
        }
    }

    /// Begin renaming `version_id` in the picker, seeding the rename buffer
    /// with its current name.
    pub(crate) fn begin_rename_version(
        &mut self,
        version_id: DevelopVersionId,
        current_name: &str,
    ) {
        self.develop.version_rename.begin(version_id, current_name);
    }

    /// Rename a Develop version (Primary included — only its `is_primary`
    /// role is immutable, not its name). The catalog resolves a colliding
    /// name to a deterministic suffix (`Version (2)`, …) and hands back the
    /// final name; surface it in the status line whenever the *version's own
    /// name actually changed to something other than what the user typed*,
    /// so a silent rename never looks like data loss — mirroring
    /// [`Self::rename_develop_snapshot`]'s before/after comparison rather
    /// than comparing the result against the raw request (which would
    /// misreport a case-only or whitespace-only request, where the catalog's
    /// own no-op path returns the version's unchanged existing name, as if it
    /// had collided with a *different* version).
    pub(crate) fn rename_version(&mut self, version_id: DevelopVersionId) {
        let Some(asset_id) = self.develop.working_id else {
            return;
        };
        let requested = self
            .develop
            .version_rename
            .buffer_for(version_id)
            .trim()
            .to_string();
        let previous_name = self
            .develop
            .develop_versions
            .iter()
            .find(|v| v.id == version_id)
            .map(|v| v.name.clone());
        match self
            .session
            .catalog
            .rename_develop_version(asset_id, version_id, &requested)
        {
            Ok(version) => {
                let changed = previous_name.as_deref() != Some(version.name.as_str());
                if let Some(existing) = self
                    .develop
                    .develop_versions
                    .iter_mut()
                    .find(|v| v.id == version_id)
                {
                    existing.name = version.name.clone();
                }
                self.develop.version_rename.cancel();
                self.reload_assets();
                self.status = if !changed {
                    "Develop version name unchanged.".to_string()
                } else if version.name == requested {
                    "Develop version renamed.".to_string()
                } else {
                    format!(
                        "Develop version renamed to \"{}\" (\"{requested}\" was already in use).",
                        version.name
                    )
                };
            }
            Err(error) => {
                self.status = format!("Couldn't rename Develop version: {error}.");
            }
        }
    }

    /// Delete an alternative Develop version (never Primary — the picker
    /// disables that control, but the catalog call is also safe to make
    /// defensively). Re-syncs to Primary when the deleted version was active
    /// (the catalog already reselected it); otherwise only the version list
    /// needs a refresh since the current selection is untouched.
    pub(crate) fn delete_version(&mut self, version_id: DevelopVersionId) {
        self.delete_version_with_primary(version_id, None, None);
    }

    pub(crate) fn delete_version_with_primary(
        &mut self,
        version_id: DevelopVersionId,
        expected_ordinal: Option<i64>,
        replacement_primary: Option<(DevelopVersionId, i64)>,
    ) {
        let Some(asset_id) = self.develop.working_id else {
            return;
        };
        let is_primary = self
            .develop
            .develop_versions
            .iter()
            .any(|v| v.id == version_id && v.is_primary);
        if is_primary != replacement_primary.is_some() {
            self.status = if is_primary {
                "Choose a surviving version to become Primary before deleting this version.".into()
            } else {
                "A Primary replacement is only used when deleting Primary.".into()
            };
            return;
        }
        let was_active = self.develop.working_version == Some(version_id);
        if was_active {
            self.resolve_for_version_change();
        }
        match self.session.catalog.delete_develop_version_with_primary(
            asset_id,
            version_id,
            expected_ordinal,
            replacement_primary,
        ) {
            Ok(()) => {
                if crate::version_compare::active(self) == Some(version_id) {
                    crate::version_compare::close(self);
                }
                if was_active {
                    match self.session.catalog.active_develop_version(asset_id) {
                        Ok(version) => self.finish_version_change(asset_id, version),
                        Err(error) => {
                            self.status = format!(
                                "Deleted Develop version, but couldn't reload the new active version: {error}. Switch photos to retry."
                            );
                            return;
                        }
                    }
                } else {
                    match self.session.catalog.develop_versions(asset_id) {
                        Ok(versions) => self.develop.develop_versions = versions,
                        Err(error) => {
                            self.status = format!(
                                "Deleted Develop version, but couldn't refresh the version list: {error}."
                            );
                            return;
                        }
                    }
                    self.reload_assets();
                }
                self.status = "Deleted Develop version.".to_string();
            }
            Err(error) => {
                self.status = format!("Couldn't delete Develop version: {error}.");
            }
        }
    }

    /// Persist the current working state atomically with one durable History row.
    /// On failure the live working state stays available for retry, while the
    /// asset cache is restored to the last successfully settled state.
    pub(crate) fn persist_working(&mut self, action: DevelopAction) -> bool {
        let (Some(asset_id), Some(version_id)) =
            (self.develop.working_id, self.develop.working_version)
        else {
            self.status =
                "Couldn't save Develop History: no active Develop version. Switch photos to retry."
                    .to_string();
            return false;
        };

        match self
            .session
            .catalog
            .commit_develop(version_id, self.develop.working(), action)
        {
            Ok(created) => {
                if let Some(entry) = created {
                    self.develop.develop_history.insert(0, entry.into());
                }
                let working = self.develop.working().clone();
                if let Some(asset) = self.asset_mut(asset_id) {
                    asset.develop = working;
                }
                self.status = crate::overlays::notices::DEVELOP_SAVED.into();
                true
            }
            Err(error) => {
                let settled = self.develop.history.settled.clone();
                if let Some(asset) = self.asset_mut(asset_id) {
                    asset.develop = settled;
                }
                self.status = format!(
                    "Couldn't save Develop edit: {error}. Your change is still visible; release the pointer or repeat the action to retry."
                );
                false
            }
        }
    }

    /// Record one settled edit. Mid-drag staging never writes the catalog, so a
    /// continuous gesture coalesces into exactly this one transaction.
    pub(crate) fn commit_edit(&mut self) {
        self.develop.history.run = None;
        if self.develop.history.asset != self.develop.working_id
            || self.develop.history.version != self.develop.working_version
            || self.develop.working() == &self.develop.history.settled
        {
            return;
        }
        let action = self.develop.history.pending_action;
        let previous = self.develop.history.settled.clone();
        if self.persist_working(action) {
            crate::timeline::push_edit(self, previous);
            self.develop.history.settled = self.develop.working().clone();
            self.develop.history.pending_action = DevelopAction::Auto;
        }
    }
}
