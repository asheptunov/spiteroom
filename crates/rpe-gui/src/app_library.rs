//! `impl RpeApp` methods for library queries, filter/sort/group state and folder relink.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

#[path = "relink_job.rs"]
pub(crate) mod relink_job;

use super::*;

impl RpeApp {
    pub(crate) fn reload_assets(&mut self) {
        let assets = self.session.catalog.all_assets().unwrap_or_default();
        self.show_assets(assets);
    }

    /// Show photos that were just read from this catalog. Reading a large one
    /// takes long enough to belong on a background thread.
    pub(crate) fn show_assets(&mut self, assets: Vec<Asset>) {
        self.assets.replace_all(assets);
        if let Some(queue) = develop_preview::background(self.preview_state.preview()) {
            queue.retain(|job| {
                self.asset(job.id)
                    .is_some_and(|a| a.path == job.path && a.frame_index == job.frame)
            });
        }
        self.hidden_assets = self.session.catalog.hidden_assets().unwrap_or_default();
        v2_library::albums::refresh(self);
        self.images.clear();
        // Drops GPU textures only — the disk cache survives, so this reload
        // re-reads 256px JPEGs instead of re-decoding every RAW (#345).
        self.thumbs.clear();
        self.imports = self.session.catalog.list_imports().unwrap_or_default();
        self.untracked_count = self.session.catalog.count_untracked().unwrap_or(0);
    }

    pub(crate) fn asset(&self, id: AssetId) -> Option<&Asset> {
        self.assets.get(id)
    }

    pub(crate) fn asset_mut(&mut self, id: AssetId) -> Option<&mut Asset> {
        self.assets.get_mut(id)
    }

    /// Delegates to [`LibraryBrowse`], which owns the filter state. These
    /// wrappers exist because the browsing methods need `self.assets` and
    /// nearly every call site already has `&self`.
    /// Distinct tags across the loaded catalog, sorted and deduped
    /// case-insensitively, for the filter bar's tag dropdown — offering only
    /// tags that actually exist avoids typos that would match nothing.
    pub(crate) fn distinct_tags(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut tags = Vec::new();
        for a in &self.assets {
            for t in &a.cull.tags {
                if seen.insert(t.to_ascii_lowercase()) {
                    tags.push(t.clone());
                }
            }
        }
        tags.sort_by_key(|t| t.to_ascii_lowercase());
        tags
    }

    pub(crate) fn visible_assets_ordered(&self) -> Vec<&Asset> {
        self.browse.visible_assets_ordered(&self.assets)
    }

    pub(crate) fn visible_asset_ids(&self) -> Vec<AssetId> {
        self.browse.visible_asset_ids(&self.assets)
    }

    pub(crate) fn selection_order(&self) -> Vec<AssetId> {
        self.browse.selection_order(&self.assets)
    }

    /// Each of these applies the browse-state change and then re-anchors the
    /// selection — the one thing [`LibraryBrowse`] can't do itself, since the
    /// selection lives in `session`.
    pub(crate) fn set_library_filter(&mut self, filter: Option<LibraryFilter>) {
        self.browse.set_library_filter(filter);
        self.after_filter_change();
    }

    pub(crate) fn set_cull_filter(&mut self, filter: CullFilter) {
        self.browse.set_cull_filter(filter);
        self.after_filter_change();
    }

    pub(crate) fn set_sort(&mut self, key: SortKey, order: SortOrder) {
        self.browse.set_sort(key, order);
        self.after_filter_change();
    }

    pub(crate) fn set_group_by(&mut self, group_by: Option<GroupBy>) {
        self.browse.set_group_by(group_by);
        self.after_filter_change();
    }

    /// Flips inter-group order only. Doesn't call `after_filter_change`:
    /// unlike `set_group_by`/`set_sort`, which change *what*/how many photos
    /// are visible or their within-section order, flipping section order
    /// can't invalidate the active selection.
    pub(crate) fn set_group_order(&mut self, order: SortOrder) {
        self.browse.set_group_order(order);
    }

    pub(crate) fn group_sections(&self, visible: &[&Asset]) -> Vec<(String, Vec<AssetId>)> {
        self.browse.group_sections(visible)
    }

    /// Re-anchor the selection after any filter change: keep it if it's still
    /// visible, move it to the first visible photo otherwise, clear it when
    /// nothing matches.
    fn after_filter_change(&mut self) {
        let visible = self.visible_asset_ids();
        if v2_library::cursor::refilter(self, &visible) {
        } else if visible.is_empty() {
            self.session.select(Vec::new());
        } else if self
            .session
            .active_id()
            .is_some_and(|id| !visible.contains(&id))
        {
            self.session.set_active(visible[0]);
        }
        self.preview_state.filmstrip_mut().set_scrolled(None);
    }

    pub(crate) fn relink_missing_folder(&mut self, old_folder: PathBuf) {
        if let Some(new_folder) = platform::pick_folder() {
            relink_job::start(
                self,
                RelinkOptions {
                    target: RelinkTarget::Folder(old_folder),
                    search: RelinkSearch::Directory(new_folder),
                    fan_out: true,
                },
            );
        }
    }

    pub(crate) fn relink_missing_asset_from_file(&mut self, id: AssetId) {
        if let Some(file) = platform::pick_file() {
            relink_job::start(
                self,
                RelinkOptions {
                    target: RelinkTarget::Asset(id),
                    search: RelinkSearch::File(file),
                    fan_out: true,
                },
            );
        }
    }

    pub(crate) fn relink_missing_asset_from_folder(&mut self, id: AssetId) {
        if let Some(folder) = platform::pick_folder() {
            relink_job::start(
                self,
                RelinkOptions {
                    target: RelinkTarget::Asset(id),
                    search: RelinkSearch::Directory(folder),
                    fan_out: true,
                },
            );
        }
    }

    pub(crate) fn apply_relink_report(&mut self, report: RelinkReport) {
        let relinked = report.relinked.len();
        let still_missing = report.still_missing.len();
        let candidates = report.candidates_hashed;
        let in_use = report.already_used.len();
        let ambiguous = report.ambiguous.len();
        let targets: std::collections::HashMap<_, _> = report
            .ambiguous_targets
            .into_iter()
            .map(|target| (target.id, target))
            .collect();
        self.overlays.relink_choices = report
            .ambiguous
            .into_iter()
            .filter_map(|(id, paths)| {
                targets
                    .get(&id)
                    .cloned()
                    .map(|target| crate::overlays::RelinkChoice { target, paths })
            })
            .collect();
        self.reload_assets();
        let filter = self.browse.library_filter().cloned();
        self.set_library_filter(filter);
        self.status = format!(
            "relinked {relinked}, {still_missing} still missing ({candidates} candidate(s) checked)"
        );
        if ambiguous > 0 {
            self.status += &format!(", {ambiguous} found in more than one place");
        }
        if in_use > 0 {
            self.status += &format!(", {in_use} matched a file another photo uses");
        }
    }

    /// Use `file` for every waiting photo that was at `old`: the frames of a
    /// burst share one file, so they move together.
    pub(crate) fn resolve_relink(
        &mut self,
        displayed: &rpe_catalog::relink::RelinkExpectedTarget,
        file: &Path,
    ) {
        if self.catalog_flow.relink.is_some() {
            self.status = "Finish or cancel the current search first.".into();
            return;
        }
        let current = self.session.catalog.get(displayed.id).ok().flatten();
        if !current
            .as_ref()
            .is_some_and(|asset| displayed.matches(asset))
        {
            self.status = "The photo changed while this choice was open. Search again.".into();
            return;
        }
        let waiting = std::mem::take(&mut self.overlays.relink_choices);
        let (matching, rest): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|choice| {
            choice.target.path == displayed.path && choice.paths.contains(&file.to_path_buf())
        });
        self.overlays.relink_choices = rest.clone();
        if matching.is_empty() {
            return;
        }
        let ids = matching.iter().map(|choice| choice.target.id).collect();
        let expected = matching.into_iter().map(|choice| choice.target).collect();
        let options = RelinkOptions {
            target: RelinkTarget::Assets(ids),
            search: RelinkSearch::File(file.to_path_buf()),
            fan_out: false,
        };
        if self.session.catalog.path().is_some() {
            relink_job::start_expected(self, options, expected, rest);
        } else {
            match rpe_catalog::relink::relink_with_expected(
                &self.session.catalog,
                &options,
                &expected,
            ) {
                Ok(report) => self.apply_relink_report(report),
                Err(e) => self.status = format!("relink failed: {e}"),
            }
        }
    }
}
