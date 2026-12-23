//! `impl RpeApp` methods for asset rating, flag, label and tag editing.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    pub(crate) fn set_rating(&mut self, id: AssetId, stars: u8) {
        if self.session.catalog.set_rating(id, stars).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.rating = stars.min(5);
            }
        }
    }

    /// Apply a star rating with toggle semantics: setting the value an asset
    /// already has clears it back to 0 (Lightroom behavior). Shared by the
    /// rating keybindings and the star strip so key and mouse agree.
    pub(crate) fn toggle_rating(&mut self, id: AssetId, stars: u8) {
        let cur = self.asset(id).map(|a| a.cull.rating).unwrap_or(0);
        let new = if cur == stars { 0 } else { stars };
        self.set_rating(id, new);
    }

    pub(crate) fn set_flag(&mut self, id: AssetId, flag: Flag) {
        if self.session.catalog.set_flag(id, flag).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.flag = flag;
            }
        }
    }

    pub(crate) fn set_label(&mut self, id: AssetId, label: ColorLabel) {
        if self.session.catalog.set_label(id, label).is_ok() {
            if let Some(a) = self.asset_mut(id) {
                a.cull.label = label;
            }
        }
    }

    /// Maps typed tag text to the spelling that should actually be stored:
    /// trimmed, and if it case-insensitively matches an existing tag anywhere
    /// in the catalog, the existing spelling is reused instead of the newly
    /// typed casing (so "Portrait" and "portrait" never become two rows).
    /// `None` for empty/whitespace-only input.
    pub(crate) fn canonical_tag(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(
            self.distinct_tags()
                .into_iter()
                .find(|t| t.eq_ignore_ascii_case(trimmed))
                .unwrap_or_else(|| trimmed.to_string()),
        )
    }

    /// Whether [`Self::tag_editor`] will actually render this frame - the
    /// only two places that call it, [`Self::library_metadata_panel`] and
    /// Develop's `develop_panel` (see `develop_view`), both require an active
    /// photo present in [`Self::assets`], and Develop additionally skips the
    /// whole panel in `develop_fullscreen`. [`Action::FocusTagField`]'s
    /// dispatch checks this before arming [`TagInput::request_focus`], so
    /// the one-shot flag can't go unconsumed this frame and then fire later
    /// on an unrelated future photo/frame (e.g. pressing the shortcut with
    /// nothing selected in Library, or while Develop is fullscreen).
    pub(crate) fn tag_editor_will_render(&self) -> bool {
        let Some(id) = self.session.active_id() else {
            return false;
        };
        if self.asset(id).is_none() {
            return false;
        }
        match self.session.module() {
            Module::Library => true,
            Module::Develop => !self.preview_state.filmstrip().fullscreen(),
        }
    }

    /// Adds `raw` (normalized via [`Self::canonical_tag`]) to every photo in
    /// [`Self::cull_targets`], mirroring [`Self::set_flag`]/[`Self::set_label`]:
    /// write through the catalog, then update the in-memory copy so
    /// group/filter-by-tag refresh without a reload.
    pub(crate) fn add_tag_to_targets(&mut self, raw: &str) {
        let Some(tag) = self.canonical_tag(raw) else {
            return;
        };
        let before = v2_library::capture(self);
        crate::bulk::save(self, |app| {
            for id in app.cull_targets() {
                if app.session.catalog.add_tag(id, &tag).is_ok() {
                    app.resync_tags(id);
                }
            }
        });
        v2_library::record(self, before);
    }

    /// Removes `tag` (the exact stored spelling, e.g. from a chip) from every
    /// photo in [`Self::cull_targets`], mirroring [`Self::add_tag_to_targets`].
    pub(crate) fn remove_tag_from_targets(&mut self, tag: &str) {
        let before = v2_library::capture(self);
        crate::bulk::save(self, |app| {
            for id in app.cull_targets() {
                if app.session.catalog.remove_tag(id, tag).is_ok() {
                    app.resync_tags(id);
                }
            }
        });
        v2_library::record(self, before);
    }

    /// Refreshes `id`'s in-memory `cull.tags` from the catalog's own
    /// [`Catalog::tags_for`] rather than hand-splicing the `Vec`, so the
    /// displayed order always matches what a reload would produce and can't
    /// drift from the DB's ordering/dedup rules.
    pub(crate) fn resync_tags(&mut self, id: AssetId) {
        self.review.tags_changed();
        if let Ok(tags) = self.session.catalog.tags_for(id) {
            if let Some(a) = self.asset_mut(id) {
                a.cull.tags = tags;
            }
        }
    }

    /// Resyncs every in-memory asset whose `cull.tags` case-insensitively
    /// contains `tag` (matching SQLite's `COLLATE NOCASE` semantics that
    /// [`Catalog::rename_tag`]/[`Catalog::delete_tag`] use), so a catalog-wide
    /// tag mutation's affected assets can't drift from what the SQL actually
    /// changed. Shared by [`Self::rename_tag_globally`]/
    /// [`Self::delete_tag_globally`] so the matching rule lives in one place.
    fn resync_assets_with_tag(&mut self, tag: &str) {
        let affected: Vec<AssetId> = self
            .assets
            .iter()
            .filter(|a| a.cull.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)))
            .map(|a| a.id)
            .collect();
        for id in affected {
            self.resync_tags(id);
        }
    }

    /// Renames `old` to `new` catalog-wide (#300), merging into `new` if it
    /// already exists (see [`Catalog::rename_tag`]). On success, every
    /// in-memory asset that carried `old` is resynced via
    /// [`Self::resync_assets_with_tag`] so group/filter-by-tag reflect the
    /// change without a reload - the same principle as
    /// [`Self::add_tag_to_targets`], just fanned out catalog-wide instead of
    /// to [`Self::cull_targets`].
    pub(crate) fn rename_tag_globally(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.session
            .catalog
            .rename_tag(old, new)
            .map_err(|e| e.to_string())?;
        self.resync_assets_with_tag(old);
        Ok(())
    }

    /// Deletes `name` catalog-wide (#300), mirroring
    /// [`Self::rename_tag_globally`]'s in-memory refresh.
    pub(crate) fn delete_tag_globally(&mut self, name: &str) -> Result<(), String> {
        self.session
            .catalog
            .delete_tag(name)
            .map_err(|e| e.to_string())?;
        self.resync_assets_with_tag(name);
        Ok(())
    }
}
