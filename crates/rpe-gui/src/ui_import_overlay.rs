//! `impl RpeApp` methods for the import overlay window and export dialog entry.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
#[path = "ui_import_dialog.rs"]
pub(crate) mod dialog;
#[path = "ui_import_drop.rs"]
mod drop;
pub(crate) use drop::drop_files;
#[path = "ui_import_gallery.rs"]
mod gallery;
#[path = "ui_import_groups.rs"]
pub(crate) mod groups;
#[path = "ui_organization.rs"]
mod organization;
#[path = "ui_import_selection.rs"]
mod selection;
#[path = "ui_import_tiles.rs"]
mod tiles;

pub(crate) fn classic_window_id() -> egui::Id {
    egui::Id::new("Import")
}

impl RpeApp {
    /// Draw the import dialog: a source row (picker + manual path), an options
    /// column (subfolders, roll handling, selection summary, Import/Cancel),
    /// and a checkable thumbnail grid of the scanned files.
    pub(crate) fn import_overlay_ui(&mut self, ctx: &egui::Context) {
        // Split the borrow rather than taking the overlay out of its field:
        // the window body needs `&mut` the overlay *and* `&mut self.thumbs`
        // (for thumbnails), which are disjoint fields, so naming them
        // separately satisfies the borrow checker without moving the overlay
        // anywhere. The overlay is therefore never detached from `self`, and
        // no early return can lose it.
        self.thumbs.pump(ctx);
        let scanning = self
            .import_flow
            .overlay
            .as_ref()
            .is_some_and(ImportOverlay::scanning);
        self.import_flow.pump_scan(&self.session.catalog, ctx);
        if scanning
            && !self
                .import_flow
                .overlay
                .as_ref()
                .is_some_and(ImportOverlay::scanning)
        {
            gallery::reset_scan_ui(ctx);
            selection::reset(ctx);
        }
        if self.overlays.settings.is_some() {
            return;
        }
        if v2::enabled(ctx) {
            if self.import_flow.overlay.is_some() {
                gallery::show(self, ctx);
            }
            return;
        }
        let catalog = &self.session.catalog;
        let thumbs = &mut self.thumbs;
        let import_busy = self.import_flow.importer.is_busy();
        let renaming = self.overlays.rename.is_busy();
        let Some(ov) = self.import_flow.overlay.as_mut() else {
            return;
        };
        let mut keep_open = true;
        let mut do_import = false;
        let mut cancel = false;
        let mut rescan = false;
        let mut cancel_scan = false;
        let mut source_changed = false;
        let mut pick = false;

        let body = |ui: &mut egui::Ui| {
            cancel_scan = ov.scan_progress(ui);
            // --- source row ---
            ui.horizontal_wrapped(|ui| {
                if crate::mouse_click::button(ui, "📂 Choose folder…") {
                    pick = true;
                }
                // Manual entry stays as the universal fallback (headless/
                // SSH, or platforms without a native picker).
                let resp = ui.add(
                    crate::v2::field(ui, &mut ov.dir)
                        .hint_text("…or type a folder path")
                        .desired_width(320.),
                );

                source_changed = resp.changed();
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    rescan = true;
                }
                if crate::mouse_click::button(ui, "Scan") {
                    rescan = true;
                }
            });
            ui.separator();

            let mut options = |ui: &mut egui::Ui, ov: &mut ImportOverlay| {
                let before = ov.recursive;
                crate::v2::import_check(ui, &mut ov.recursive, "Include subfolders");
                if ov.recursive != before {
                    rescan = true;
                }
                ui.separator();

                ui.strong("RAW bursts");
                gallery::burst(ui, ov);
                ui.separator();

                // --- file handling (Add vs Copy) ---
                if !organization::show(ui, ov, catalog) {
                    ui.strong("File handling");
                    crate::v2::dropdown("import_handling")
                            .selected_text(if ov.copy {
                                "copy to a folder"
                            } else {
                                "add in place"
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut ov.copy, false, "add in place");
                                ui.selectable_value(&mut ov.copy, true, "copy to a folder");
                            })
                            .response
                            .on_hover_text(
                                "Choose Add to keep photos in place or Copy to import copies from a new folder.",
                            );
                    if ov.copy {
                        ui.horizontal_wrapped(|ui| {
                            if crate::mouse_click::button(ui, "Destination…") {
                                if let Some(dir) = platform::pick_folder() {
                                    ov.copy_dest = dir.display().to_string();
                                }
                            }
                        });
                        ui.add(
                            crate::v2::field(ui, &mut ov.copy_dest)
                                .hint_text("copy destination folder"),
                        );
                        crate::v2::import_check(ui, &mut ov.dated, "Dated subfolders")
                            .on_hover_text(
                                "Organize copies by capture date in YYYY/YYYY-MM-DD folders",
                            );
                    }
                    ui.separator();
                }
                if ov.extract_frames {
                    crate::v2::note(
                        ui,
                        "Separate DNGs need extra space in addition to the original bursts.",
                    );
                }
                // --- selection summary + bulk toggles ---
                let total = ov.rows.len();
                ov.duplicate_review(ui);
                let selected = ov.rows.iter().filter(|(_, c)| *c).count();
                let bytes: u64 = ov
                    .rows
                    .iter()
                    .filter(|(_, c)| *c)
                    .map(|(s, _)| s.file_size)
                    .sum();
                let dups = ov.rows.iter().filter(|(c, _)| c.already_imported).count();
                ui.label(format!(
                    "{selected} of {total} selected ({})",
                    fmt_bytes(bytes)
                ));
                if dups > 0 {
                    ui.label(format!("{dups} already in catalog"));
                }
                ui.horizontal_wrapped(|ui| {
                    if crate::mouse_click::button(ui, "Check all") {
                        selection::reset(ctx);
                        for (c, checked) in &mut ov.rows {
                            *checked = !c.already_imported;
                        }
                    }
                    if crate::mouse_click::button(ui, "Uncheck all") {
                        selection::reset(ctx);
                        for (_, checked) in &mut ov.rows {
                            *checked = false;
                        }
                    }
                });
                ui.separator();

                ui.horizontal_wrapped(|ui| {
                    let needs_dest = ov.needs_destination();
                    if ui
                        .add_enabled(
                            selected > 0
                                && !ov.scanning()
                                && ov.scan_error().is_none()
                                && !source_changed
                                && !import_busy
                                && !renaming
                                && !needs_dest,
                            if ov.move_files {
                                crate::v2::destructive_button(ui, "Import and move originals")
                            } else {
                                egui::Button::new("Import")
                            },
                        )
                        .on_hover_text(if import_busy {
                            "An import is already running"
                        } else if needs_dest {
                            "Pick a copy destination first"
                        } else {
                            "Import the checked photos in the background"
                        })
                        .clicked()
                    {
                        do_import = true;
                    }
                    cancel = ui.button("Cancel").clicked();
                });
                if renaming {
                    ui.label(rename_flow::BUSY);
                }
            };
            let mut grid = |ui: &mut egui::Ui, ov: &mut ImportOverlay| {
                if let Some(e) = ov.scan_error() {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        format!("Could not scan this folder. {e}"),
                    );
                    return;
                }
                if ov.rows.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(if ov.scanned() {
                            "No supported photos found in this folder."
                        } else {
                            "Choose a folder to scan for photos."
                        })
                    });
                    return;
                }
                // Decode happens on the thumbnail pool, which each cell
                // feeds only while it is on screen (#345), so a big folder
                // costs a viewport's worth of work rather than a sweep over
                // every file. `ThumbStore::pump` asks for the repaints that
                // let finished decodes land.
                selection::grid(ui, ov, thumbs);
            };
            {
                egui::Panel::right("import_options")
                    .resizable(false)
                    .default_size(230.)
                    .show_inside(ui, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| options(ui, ov));
                    });
                egui::CentralPanel::default().show_inside(ui, |ui| grid(ui, ov));
            }
        };
        {
            let window = egui::Window::new("Import")
                .id(classic_window_id())
                .collapsible(false)
                .resizable(true)
                .default_size(ctx.content_rect().size() * 0.85)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .open(&mut keep_open)
                .show(ctx, body);
            crate::v2_focus::hold(&window);
        }

        if pick {
            if let Some(dir) = platform::pick_folder() {
                drop::reset(ctx);
                ov.dir = dir.display().to_string();
                rescan = true;
            }
        }
        // The overlay borrow ends here; everything below needs all of `self`.
        if rescan || do_import || cancel || !keep_open {
            selection::reset(ctx);
        }
        if source_changed {
            drop::reset(ctx);
        }
        if rescan {
            self.import_flow.rescan(ctx, drop::sources(ctx));
        } else if source_changed || cancel_scan {
            self.import_flow.cancel_scan(cancel_scan && !source_changed);
        }

        if do_import {
            // Take only on the paths that close the dialog, so the overlay is
            // consumed exactly when it stops being open.
            if let Some(ov) = self.import_flow.overlay.take() {
                self.import_checked(ctx, &ov);
            }
        } else if !keep_open || cancel {
            self.import_flow.cancel_scan(false);
            self.import_flow.overlay = None;
        }
    }

    pub(crate) fn open_export_dialog(&mut self) {
        self.open_export_dialog_for(self.cull_targets());
    }

    /// Open the export dialog for an explicit set of ids (the right-click
    /// menu's resolved target — #322) rather than reading the live selection
    /// via [`Self::cull_targets`]. This keeps a context-menu Export on an
    /// unselected photo from clobbering an existing multi-selection the way
    /// selecting `ids` first would; [`export_settings_for`] still resolves
    /// live-vs-saved settings correctly either way since it keys off
    /// `active_id`, which this never touches.
    pub(crate) fn open_export_dialog_for(&mut self, ids: Vec<AssetId>) {
        if ids.is_empty() {
            return;
        }
        self.export_flow.dialog = Some(ExportDialog {
            destination: export_destination::Choice::new(self),
            assets: ids,
            quality: DEFAULT_JPEG_QUALITY,
            output: Default::default(),
        });
    }
}
