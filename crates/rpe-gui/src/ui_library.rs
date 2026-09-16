//! `impl RpeApp` methods for the top bar and library grid view.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    pub(crate) fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar").show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                // The eye band *is* the wordmark: a wide slit of the cat
                // watching the workspace. The name is not repeated as text --
                // the window title, the update status at the end of this bar,
                // and About all still carry it. The band grows sideways, so it
                // never sets the bar's height.
                branding::eye_band(ui, ui.text_style_height(&egui::TextStyle::Heading));
                ui.separator();

                // File menu — export lives here (Lightroom-style), not inline
                // in the develop sidebar, so it can grow richer options.
                let active = self.session.active_id();
                ui.menu_button("File", |ui| {
                    if ui
                        .button("Import…")
                        .on_hover_text("Scan a folder and choose which photos to import")
                        .clicked()
                    {
                        self.open_import_overlay();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            !self.export_targets().is_empty(),
                            egui::Button::new("Export…"),
                        )
                        .on_hover_text(
                            "Configure and export the selected photo(s) (or the active image)",
                        )
                        .clicked()
                    {
                        self.open_export_dialog();
                        ui.close();
                    }
                    let can_delete = self.session.module() == Module::Library
                        && (!self.session.selection().is_empty() || active.is_some());
                    if ui
                        .add_enabled(can_delete, egui::Button::new("Delete Photo(s)…"))
                        .on_hover_text(
                            "Remove the selected photo(s) from the catalog, or move their \
                             files to the Trash (Delete/Backspace)",
                        )
                        .clicked()
                    {
                        self.open_delete_prompt();
                        ui.close();
                    }
                    if ui.button("Settings...").clicked() {
                        self.open_settings_overlay();
                        ui.close();
                    }
                    if ui.button(format!("About {}", branding::APP_NAME)).clicked() {
                        self.overlays.about = true;
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            !self.update_flow.checker.is_busy(),
                            egui::Button::new("Check for Updates"),
                        )
                        .on_hover_text("Check for a newer release")
                        .clicked()
                    {
                        self.start_update_check(ui.ctx(), false);
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button("Back Up Catalog Now")
                        .on_hover_text("Take a manual backup into the catalog's backups/ folder")
                        .clicked()
                    {
                        self.status = match self.session.catalog.backup(BackupReason::Manual) {
                            Ok(info) => format!("backed up to {}", info.path.display()),
                            Err(e) => format!("backup failed: {e}"),
                        };
                        ui.close();
                    }
                    if ui.button("Check Catalog Integrity…").clicked() {
                        self.open_integrity_overlay();
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button("Export Diagnostic Bundle…")
                        .on_hover_text("Review and save privacy-redacted support diagnostics")
                        .clicked()
                    {
                        self.open_diagnostics_overlay();
                        ui.close();
                    }
                    if ui.button("Manage Tags…").clicked() {
                        self.open_manage_tags_overlay();
                        ui.close();
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Active background work renders through the shared task
                    // strip (#60); the plain status line sits beside it.
                    let mut active = Vec::new();
                    let mut import_task = None;
                    if let Some((done, total)) = self.import_flow.importer.progress() {
                        import_task = Some(active.len());
                        active.push(TaskStatus {
                            label: "Importing".into(),
                            progress: Some((done, total)),
                            cancelable: true,
                        });
                    }
                    if self.export_flow.exporter.is_busy() {
                        // Determinate, phase-labelled progress (#60): e.g.
                        // "Exporting — Rendering" with the bar at that phase's
                        // weight. Falls back to a bare "Exporting" spinner until
                        // the first phase is reported.
                        let label = match self.export_flow.exporter.phase_label() {
                            Some(phase) => format!("Exporting — {phase}"),
                            None => "Exporting".into(),
                        };
                        active.push(TaskStatus {
                            label,
                            progress: self.export_flow.exporter.progress(),
                            cancelable: false,
                        });
                    }
                    if tasks::tasks_ui(ui, &active) == import_task && import_task.is_some() {
                        self.import_flow.importer.cancel();
                    }
                    ui.label(&self.status);
                });
            });

            // The module switcher gets its own band below the menu strip
            // (#410): it is the app's primary navigation, so it must not share
            // the menu's visual weight or its hit-target scale.
            ui.separator();
            self.module_switcher_band(ui);
        });
    }

    /// The Library / Develop band (#410). Thin wrapper that hands the session's
    /// state to the stateless widget and applies whatever it returns, so module
    /// switching stays a single call site.
    fn module_switcher_band(&mut self, ui: &mut egui::Ui) {
        let active = self.session.module();
        let has_photo = self.session.active_id().is_some();
        let selected = module_switcher::switcher_ui(ui, active, |module| match module {
            // Develop needs something to develop; Library is always reachable,
            // including as the way back out of an empty Develop.
            Module::Develop => has_photo,
            Module::Library => true,
        });
        if let Some(module) = selected {
            self.session.enter_module(module);
        }
    }

    /// Library-side per-photo metadata panel (#299): shows the active photo's
    /// name and the shared [`Self::tag_editor`], so tags can be assigned
    /// without opening Develop. A muted placeholder stands in when nothing is
    /// selected, rather than an empty panel.
    pub(crate) fn library_metadata_panel(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self
            .session
            .active_id()
            .filter(|id| self.asset(*id).is_some())
        else {
            ui.weak("Select a photo to view and edit its tags.");
            return;
        };
        ui.heading(truncate(&self.asset(id).unwrap().display_name(), 28));
        ui.separator();
        self.tag_editor(ui, id);
    }

    pub(crate) fn library_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Absorb thumbnails the pool finished and request the visible ones, so
        // a harness that only calls `library_view` still drives decoding.
        self.thumbs.pump(ctx);
        egui::Panel::left("library_folders")
            .resizable(true)
            .default_size(260.0)
            .size_range(200.0..=420.0)
            .show_inside(ui, |ui| self.library_sidebar(ui));

        // Only reserved when there's a photo to show metadata for - an empty
        // selection would otherwise permanently cost the grid ~300px of
        // width for a single placeholder sentence.
        if self
            .session
            .active_id()
            .is_some_and(|id| self.asset(id).is_some())
        {
            egui::Panel::right("library_metadata")
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=480.0)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.library_metadata_panel(ui));
                });
        }

        egui::CentralPanel::default().show_inside(ui, |ui| {
            if self.assets.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label("Catalog is empty - choose File → Import… to add photos.");
                });
                return;
            }

            // The bar renders even when it filters everything out — it's the
            // only way to clear the filter again.
            self.filter_bar(ui);
            self.sort_bar(ui);
            self.group_bar(ui);
            ui.separator();

            // Computed once and reused below for the empty check, the paths
            // map, and the render loop — `visible_assets_ordered` filters and
            // sorts the whole catalog, so calling it more than once per frame
            // is wasted work on a large library (#8).
            let visible = self.visible_assets_ordered();
            if visible.is_empty() {
                let msg = if self.browse.cull_filter().is_active() {
                    "No photos match the filter."
                } else {
                    "No photos in the selected folder."
                };
                ui.centered_and_justified(|ui| {
                    ui.label(msg);
                });
                return;
            }
            let sections = self.group_sections(&visible);
            // `sections` holds only ids, so the borrow of `self.assets`
            // behind `visible` ends here — deliberately, so the render loop
            // below can take `&mut self`. Each cell re-reads its path from
            // the snapshot in O(1) instead of the id→PathBuf map this used to
            // build per frame, which cloned a `PathBuf` per visible asset and
            // undid `visible_assets_ordered`'s no-clone design (#392).
            drop(visible);
            let order = dedup_section_order(&sections);
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (key, ids) in &sections {
                    let collapsed = self.browse.is_collapsed(key);
                    if self.browse.grouping().0.is_some() {
                        let caret = if collapsed { "▶" } else { "▼" };
                        if ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{caret} {key} ({})", ids.len()))
                                        .heading(),
                                )
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text(if collapsed {
                                "Click to expand"
                            } else {
                                "Click to collapse"
                            })
                            .clicked()
                        {
                            self.browse.toggle_collapsed(key);
                        }
                        ui.add_space(4.0);
                    }
                    // Collapsing only skips rendering this section's
                    // thumbnails; `order` (built from `sections` above, before
                    // this loop) still lists a collapsed section's ids in
                    // position, so shift-range selection and arrow navigation
                    // are unaffected either way (#8 follow-up).
                    if !collapsed {
                        ui.horizontal_wrapped(|ui| {
                            for id in ids {
                                let selected = self.session.is_selected(*id);
                                if let Some(click) = self.thumb_cell(ui, *id, selected) {
                                    self.on_thumb_click(
                                        ui,
                                        *id,
                                        &order,
                                        click == ThumbClick::Double,
                                    );
                                }
                            }
                        });
                    }
                    if self.browse.grouping().0.is_some() {
                        ui.add_space(12.0);
                    }
                }
            });
        });
    }
}
