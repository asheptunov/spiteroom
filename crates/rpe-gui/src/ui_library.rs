//! `impl RpeApp` methods for the top bar and library grid view.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

use crate::offscreen_cells::{OffscreenCells, GRID_CELL};

#[path = "ui_history_menu.rs"]
mod history;
use history::history_menu;

impl RpeApp {
    pub(crate) fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar").show_inside(ui, |ui| {
            // The menu strip is its own thin utility row: menus only, at menu
            // weight. The brand, the primary navigation, and the status all
            // live in the taller band below it.
            ui.horizontal(|ui| {
                // File menu — export lives here (Lightroom-style), not inline
                // in the develop sidebar, so it can grow richer options.
                self.file_menu(ui);
            });

            // The tall band: the cat on the left, the module switcher centred,
            // and status/background work on the right. One row carries the
            // brand, the primary navigation, and what the app is doing.
            ui.separator();
            ui.horizontal(|ui| {
                self.module_switcher_band(ui);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.tasks_strip(ui);
                    // A long message must not run over the module switcher.
                    ui.add(egui::Label::new(&self.status).truncate())
                        .on_hover_text(&self.status);
                });
            });
            crate::denoise_selection::warnings(self);
            if let Some((job, waiting)) = crate::ui_denoise_queue::current(self) {
                ui.horizontal(|ui| crate::ui_denoise_queue::show(self, ui, &job, waiting));
            }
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
        let Some(id) =
            crate::v2_library::cursor::photo(self).filter(|id| self.asset(*id).is_some())
        else {
            crate::v2::note(ui, "Select a photo to view and edit its tags.");
            return;
        };
        if !crate::v2::enabled(ui.ctx()) {
            ui.heading(truncate(&self.asset(id).unwrap().display_name(), 28));
            ui.separator();
        }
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
                    ui.label("Catalog is empty - choose File > Import… to add photos.");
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
            let cells = OffscreenCells::begin(ctx, "grid", GRID_CELL);
            let Ok(mut cells) = cells.lock() else { return };
            let mut layout = crate::app_driver::classic_grid::Layout::begin(ui);
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (key, ids) in &sections {
                    let collapsed = self.browse.is_collapsed(key);
                    if self.browse.grouping().0.is_some() {
                        let caret = if collapsed { "⏵" } else { "⏷" };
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
                            layout.section();
                            for (index, id) in ids.iter().enumerate() {
                                // A move's target is drawn however far off it is.
                                if layout.want != Some(*id) && cells.skip(ui, ids, index) {
                                    layout.cell(ui, *id);
                                    continue;
                                }
                                let selected = self.session.is_selected(*id);
                                let (click, drawn) = self.thumb_cell(ui, *id, selected);
                                cells.drew(*id, drawn);
                                layout.cell(ui, *id);
                                if let Some(click) = click {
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
            layout.save(ctx);
        });
    }
}

impl RpeApp {
    pub(crate) fn file_menu(&mut self, ui: &mut egui::Ui) {
        let active = self.session.active_id();
        let items = |ui: &mut egui::Ui| {
            if v2::enabled(ui.ctx()) {
                v2::menu(ui);
            } else {
                if crate::mouse_click::button(ui, "Try New UI") {
                    self.review = Default::default();
                    v2::enable(ui.ctx(), true);
                    ui.close();
                }
                ui.separator();
            }
            self.catalog_menu(ui);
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
                    !self.cull_targets().is_empty(),
                    egui::Button::new("Export…"),
                )
                .on_hover_text("Configure and export the selected photo(s) (or the active image)")
                .clicked()
            {
                self.open_export_dialog();
                ui.close();
            }
            if crate::denoise_selection::button(self, ui) {
                ui.close();
            }
            history_menu(self, ui);
            if !v2::enabled(ui.ctx()) {
                let can_delete = self.session.module() == Module::Library
                    && (!self.session.selection().is_empty() || active.is_some());
                if ui
                    .add_enabled(
                        can_delete,
                        egui::Button::new(v2::destructive(ui, "Delete Photo(s)…")),
                    )
                    .on_hover_text(
                        "Remove the selected photo(s) from the catalog, or move their \
                             files to the Trash (Delete/Backspace)",
                    )
                    .clicked()
                {
                    self.open_delete_prompt();
                    ui.close();
                }
            } else {
                ui.separator();
                crate::diagnostics::feedback::menu_item(self, ui);
                if crate::mouse_click::button(ui, "Settings") {
                    self.open_settings_overlay();
                    if let Some(o) = &mut self.overlays.settings {
                        o.tab = SettingsTab::Interface;
                    }
                    v2_glass::close(ui.ctx());
                    ui.close();
                }
                return;
            }
            if crate::mouse_click::button(ui, "Settings...") {
                self.open_settings_overlay();
                ui.close();
            }
            if crate::mouse_click::button(ui, format!("About {}", branding::APP_NAME)) {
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
            ui.separator();
            crate::diagnostics::feedback::classic_menu_items(self, ui);
            if crate::mouse_click::button(ui, "Manage Tags…") {
                self.open_manage_tags_overlay();
                ui.close();
            }
        };
        if v2::enabled(ui.ctx()) {
            let file = v2::icon(ui, "File", "menu");
            ui.data_mut(|d| d.insert_temp(egui::Id::new("file center"), file.rect.center()));
            egui::Popup::menu(&file)
                .id(egui::Id::new("gallery file"))
                .sense(crate::v2_focus::SURFACE)
                .show(|ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ui.ctx().content_rect().height() - 85.).max(96.))
                        .show(ui, items);
                });
        } else {
            ui.menu_button("File", items);
        }
    }
    pub(crate) fn tasks_strip(&mut self, ui: &mut egui::Ui) {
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
        let export_task = self.export_flow.exporter.is_busy().then_some(active.len());
        if export_task.is_some() {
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
                cancelable: self.export_flow.exporter.can_cancel(),
            });
        }
        let copy = &self.overlays.copy;
        let copy_task = copy.is_busy().then_some(active.len());
        if copy_task.is_some() {
            active.push(TaskStatus {
                label: copy.label().into(),
                progress: copy.progress(),
                cancelable: !copy.is_cancelling(),
            });
        }
        let mut rename_task = None;
        let now = ui.input(|i| i.time);
        if let Some(progress) = self.overlays.rename.progress(now) {
            rename_task = Some(active.len());
            let (label, count) = crate::rename_flow::task(progress);
            active.push(TaskStatus {
                label: if self.overlays.rename.moving() {
                    "Moving originals"
                } else {
                    label
                }
                .into(),
                progress: count,
                cancelable: progress.1 > 1,
            });
        }
        match tasks::tasks_ui(ui, &active) {
            task @ Some(_) if task == import_task => self.import_flow.importer.cancel(),
            task @ Some(_) if task == export_task => self.export_flow.exporter.cancel(),
            task @ Some(_) if task == copy_task => self.overlays.copy.cancel(),
            task @ Some(_) if task == rename_task => self.overlays.rename.cancel(),
            _ => {}
        }
    }
}
