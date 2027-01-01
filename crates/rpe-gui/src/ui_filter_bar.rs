//! `impl RpeApp` methods for the filter/sort/group bars and sidebar sections.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Lightroom-style filter bar above the Library grid (#165): star rating
    /// read through a ≥/=/≤ comparator toggle (Lightroom's, default ≥;
    /// `Unrated` means exactly none) and pick/reject state. Every control
    /// toggles — clicking the active one clears it — and the whole bar
    /// composes with the sidebar selection.
    pub(crate) fn filter_bar(&mut self, ui: &mut egui::Ui) {
        let shown = self.browse.visible_count(&self.assets);
        let mut next = self.browse.cull_filter().clone();
        let mut op = self.browse.rating_op();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Filter").weak());
            ui.add_space(4.0);
            let stars = match next.rating {
                Some(RatingFilter::AtLeast(n))
                | Some(RatingFilter::Exactly(n))
                | Some(RatingFilter::Less(n))
                | Some(RatingFilter::Greater(n))
                | Some(RatingFilter::NotEqual(n))
                | Some(RatingFilter::AtMost(n)) => n,
                _ => 0,
            };
            if ui
                .button(op.symbol())
                .on_hover_text(format!(
                    "Change the rating comparison. Currently {} the selected rating.",
                    op.describe()
                ))
                .clicked()
            {
                op = op.cycle();
                if stars > 0 {
                    next.rating = Some(op.apply(stars));
                }
            }
            for n in 1..=5u8 {
                if ui
                    .selectable_label(n <= stars, "★")
                    .on_hover_text(format!("Show photos rated {} {n} star(s)", op.describe()))
                    .clicked()
                {
                    next.rating = if stars == n { None } else { Some(op.apply(n)) };
                }
            }
            let unrated = next.rating == Some(RatingFilter::Unrated);
            if ui
                .selectable_label(unrated, "Unrated")
                .on_hover_text("Show only photos with no star rating")
                .clicked()
            {
                next.rating = if unrated {
                    None
                } else {
                    Some(RatingFilter::Unrated)
                };
            }
            ui.separator();
            for (flag, label, hover) in [
                (Flag::Pick, "Picked", "Show only picked photos"),
                (Flag::Unflagged, "Unflagged", "Show only unflagged photos"),
                (Flag::Reject, "Rejected", "Show only rejected photos"),
            ] {
                let on = next.flag == Some(flag);
                if ui
                    .selectable_label(on, label)
                    .on_hover_text(hover)
                    .clicked()
                {
                    next.flag = if on { None } else { Some(flag) };
                }
            }
            ui.separator();
            for label in [
                ColorLabel::Red,
                ColorLabel::Yellow,
                ColorLabel::Green,
                ColorLabel::Blue,
                ColorLabel::Purple,
                ColorLabel::None,
            ] {
                let text = match label {
                    ColorLabel::None => "Unlabeled",
                    ColorLabel::Red => "Red",
                    ColorLabel::Yellow => "Yellow",
                    ColorLabel::Green => "Green",
                    ColorLabel::Blue => "Blue",
                    ColorLabel::Purple => "Purple",
                };
                let on = next.label == Some(label);
                if ui
                    .selectable_label(on, egui::RichText::new(text).color(label_color(label)))
                    .on_hover_text(format!("Show only photos labeled {text}"))
                    .clicked()
                {
                    next.label = if on { None } else { Some(label) };
                }
            }
            let tags = self.distinct_tags();
            if !tags.is_empty() {
                ui.separator();
                crate::v2::dropdown("filter_tag_combo")
                    .selected_text(next.tag.as_deref().unwrap_or("Tag"))
                    .show_ui(ui, |ui| {
                        for tag in &tags {
                            let on = next
                                .tag
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(tag));
                            if ui.selectable_label(on, tag).clicked() {
                                next.tag = if on { None } else { Some(tag.clone()) };
                            }
                        }
                    });
            }
            if self.browse.cull_filter().is_active() {
                ui.separator();
                if crate::mouse_click::button(ui, "Clear") {
                    next = CullFilter::default();
                }
                ui.label(egui::RichText::new(format!("{shown} of {}", self.assets.len())).weak());
            }
        });
        self.browse.set_rating_op(op);
        if next != *self.browse.cull_filter() {
            self.set_cull_filter(next);
        }
    }

    /// Library sort control (#8): a key combo plus a direction toggle,
    /// mirroring the filter bar's visual weight. Drives the single
    /// [`Self::visible_assets_ordered`] materializer, so the grid, filmstrip,
    /// and select-all order always agree.
    pub(crate) fn sort_bar(&mut self, ui: &mut egui::Ui) {
        let mut key = self.browse.sort().0;
        let mut order = self.browse.sort().1;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Sort").weak());
            ui.add_space(4.0);
            crate::v2::dropdown("sort_key_combo")
                .selected_text(sort_key_label(key))
                .show_ui(ui, |ui| {
                    for k in SortKey::ALL {
                        ui.selectable_value(&mut key, k, sort_key_label(k));
                    }
                });
            let (glyph, hover) = match order {
                SortOrder::Asc => ("⏫", "Sort in descending order"),
                SortOrder::Desc => ("⏬", "Sort in ascending order"),
            };
            if ui.button(glyph).on_hover_text(hover).clicked() {
                order = order.toggled();
            }
        });
        if key != self.browse.sort().0 || order != self.browse.sort().1 {
            self.set_sort(key, order);
        }
    }

    /// Library group-by control (#8): a "None" + ten `GroupBy` dimensions
    /// combo, mirroring `sort_bar`'s shape. Picking a value renders the grid
    /// as sections (see `group_sections`/`library_view`). A direction toggle
    /// (#8 follow-up) mirrors `sort_bar`'s ⏫/⏬ button but flips inter-group
    /// order only — within-section photo order is unaffected — so it's
    /// hidden when `group_by` is `None`, where there are no sections to
    /// reorder.
    pub(crate) fn group_bar(&mut self, ui: &mut egui::Ui) {
        let mut group_by = self.browse.grouping().0;
        let mut group_order = self.browse.grouping().1;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Group by").weak());
            ui.add_space(4.0);
            crate::v2::dropdown("group_by_combo")
                .selected_text(group_by_label(group_by))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut group_by, None, group_by_label(None));
                    for g in GroupBy::ALL {
                        ui.selectable_value(&mut group_by, Some(g), group_by_label(Some(g)));
                    }
                });
            if group_by.is_some() {
                let (glyph, hover) = match group_order {
                    SortOrder::Asc => ("⏫", "Sort groups in descending order"),
                    SortOrder::Desc => ("⏬", "Sort groups in ascending order"),
                };
                if ui.button(glyph).on_hover_text(hover).clicked() {
                    group_order = group_order.toggled();
                }
            }
        });
        if group_by != self.browse.grouping().0 {
            self.set_group_by(group_by);
        }
        if group_order != self.browse.grouping().1 {
            self.set_group_order(group_order);
        }
    }

    pub(crate) fn library_sidebar(&mut self, ui: &mut egui::Ui) {
        crate::v2_library::shoots::sidebar(self, ui);
        if crate::v2::enabled(ui.ctx()) {
            if self.browse.library_filter().is_some()
                && crate::mouse_click::button(ui, "All photos")
            {
                self.set_library_filter(None);
            }
            ui.collapsing("Imports", |ui| self.imports_section(ui));
            ui.collapsing("Folders", |ui| self.folders_section(ui));
            if !self.hidden_assets.is_empty() {
                ui.collapsing("Hidden folders", |ui| self.hidden_folders_section(ui));
            }
            return;
        }
        let all_label = format!("All Photos ({})", self.assets.len());
        if ui
            .selectable_label(self.browse.library_filter().is_none(), all_label)
            .clicked()
        {
            self.set_library_filter(None);
        }
        ui.separator();

        self.imports_section(ui);
        ui.separator();
        self.folders_section(ui);
        if !self.hidden_assets.is_empty() {
            ui.separator();
            self.hidden_folders_section(ui);
        }
    }

    /// Folders removed from the catalog (issue #231), each with a "Restore"
    /// action. Only rendered when at least one asset is hidden. Reuses
    /// [`rpe_catalog::folder_tree`] over `hidden_assets`, so nesting and
    /// recursive counts match `folders_section` exactly.
    fn hidden_folders_section(&mut self, ui: &mut egui::Ui) {
        if !crate::v2::enabled(ui.ctx()) {
            ui.heading("Hidden");
        }
        ui.add_space(4.0);
        let folders = rpe_catalog::folder_tree(&self.hidden_assets);
        let mut restore: Option<rpe_catalog::FolderFilter> = None;
        egui::ScrollArea::vertical()
            .id_salt("hidden_folders_section")
            .show(ui, |ui| {
                for folder in &folders {
                    ui.horizontal(|ui| {
                        ui.add_space(folder.depth as f32 * 14.0);
                        let hover = folder
                            .path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "Assets with no known parent folder".to_string());
                        ui.weak(format!("{} ({})", folder.label, folder.total_assets))
                            .on_hover_text(hover);
                        if ui
                            .small_button("Restore")
                            .on_hover_text("Bring this folder back into the catalog")
                            .clicked()
                        {
                            restore = Some(folder.filter());
                        }
                    });
                }
            });
        if let Some(filter) = restore {
            self.restore_hidden_folder(filter);
        }
    }

    fn imports_section(&mut self, ui: &mut egui::Ui) {
        if !crate::v2::enabled(ui.ctx()) {
            ui.heading("Imports");
        }
        ui.add_space(4.0);
        // Rows read `self.imports`/`self.browse`'s filter by reference and only
        // record a click; `set_library_filter` (which mutates `self`) runs
        // after the scroll area closure ends, so no per-frame clone is needed
        // just to sidestep the borrow.
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("imports_section")
            .max_height(200.0)
            .show(ui, |ui| {
                for info in &self.imports {
                    let target = LibraryFilter::Import(ImportFilter::Known(info.id));
                    let selected = self.browse.library_filter() == Some(&target);
                    let label = import_row_label(info);
                    let hover = info.source.as_deref().unwrap_or("no source recorded");
                    if ui
                        .selectable_label(selected, label)
                        .on_hover_text(hover)
                        .clicked()
                    {
                        clicked = Some(target);
                    }
                }
                if self.untracked_count > 0 {
                    let target = LibraryFilter::Import(ImportFilter::Untracked);
                    let selected = self.browse.library_filter() == Some(&target);
                    let label = format!("(untracked) ({})", self.untracked_count);
                    if ui
                        .selectable_label(selected, label)
                        .on_hover_text("Photos imported before import tracking")
                        .clicked()
                    {
                        clicked = Some(target);
                    }
                }
            });
        if let Some(target) = clicked {
            self.set_library_filter(Some(target));
        }
    }

    /// Flip a folder's collapsed state and persist it. Collapse state is
    /// low-stakes UI state, so a failed save degrades silently (it's also
    /// flushed again on a clean exit); we don't interrupt the user with an
    /// error dialog the way a keybinding save failure does.
    pub(crate) fn toggle_folder_collapsed(&mut self, path: PathBuf) {
        if !self.settings_flow.settings.collapsed_folders.remove(&path) {
            self.settings_flow.settings.collapsed_folders.insert(path);
        }
        let _ = self.persist_settings();
    }
}
