//! `impl RpeApp` methods for the import overlay window and export dialog entry.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Draw the import dialog: a source row (picker + manual path), an options
    /// column (subfolders, roll handling, selection summary, Import/Cancel),
    /// and a checkable thumbnail grid of the scanned files.
    pub(crate) fn import_overlay_ui(&mut self, ctx: &egui::Context) {
        // Split the borrow rather than taking the overlay out of its field:
        // the window body needs `&mut` the overlay *and* `&mut self.images`
        // (for thumbnails), which are disjoint fields, so naming them
        // separately satisfies the borrow checker without moving the overlay
        // anywhere. The overlay is therefore never detached from `self`, and
        // no early return can lose it.
        let images = &mut self.images;
        let import_busy = self.import_flow.importer.is_busy();
        let Some(ov) = self.import_flow.overlay.as_mut() else {
            return;
        };
        let mut keep_open = true;
        let mut do_import = false;
        let mut cancel = false;
        let mut rescan = false;
        let mut pick = false;
        egui::Window::new("Import")
            .collapsible(false)
            .resizable(true)
            .default_size(ctx.content_rect().size() * 0.85)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                // --- source row ---
                ui.horizontal(|ui| {
                    if ui.button("📂 Choose folder…").clicked() {
                        pick = true;
                    }
                    // Manual entry stays as the universal fallback (headless/
                    // SSH, or platforms without a native picker).
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut ov.dir)
                            .hint_text("…or type a folder path")
                            .desired_width(320.0),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        rescan = true;
                    }
                    if ui.button("Scan").clicked() {
                        rescan = true;
                    }
                });
                ui.separator();

                // --- options column ---
                egui::Panel::right("import_options")
                    .resizable(false)
                    .default_size(230.0)
                    .show_inside(ui, |ui| {
                        let before = ov.recursive;
                        ui.checkbox(&mut ov.recursive, "Include subfolders");
                        if ov.recursive != before {
                            rescan = true;
                        }
                        ui.separator();

                        ui.label("Roll bursts (multi-frame files)");
                        {
                            use rpe_catalog::RollPolicy;
                            let label = match ov.rolls {
                                RollPolicy::Unpack => "unpack every frame",
                                RollPolicy::First => "first frame only",
                                RollPolicy::Skip => "skip roll files",
                            };
                            egui::ComboBox::from_id_salt("import_rolls")
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut ov.rolls,
                                        RollPolicy::Unpack,
                                        "unpack every frame",
                                    );
                                    ui.selectable_value(
                                        &mut ov.rolls,
                                        RollPolicy::First,
                                        "first frame only",
                                    );
                                    ui.selectable_value(
                                        &mut ov.rolls,
                                        RollPolicy::Skip,
                                        "skip roll files",
                                    );
                                })
                                .response
                                .on_hover_text(
                                    "How to import RAW-burst rolls (e.g. Canon burst CR3s): \
                                     every frame as its own photo, just the first, or not at all",
                                );

                            // Extraction only makes sense when unpacking every
                            // frame — First/Skip keep the container, so there's
                            // nothing to split.
                            let can_extract = ov.rolls == RollPolicy::Unpack;
                            ui.add_enabled_ui(can_extract, |ui| {
                                ui.checkbox(
                                    &mut ov.extract_frames,
                                    "Extract each frame to its own file",
                                )
                                .on_hover_text(
                                    "Write every burst frame as its own standalone DNG so a \
                                     single frame can be deleted without touching the others. \
                                     Costs ~N× the storage. When adding in place, the original \
                                     burst file is moved to the Trash once all frames are \
                                     verified; when copying, the source is left untouched.",
                                );
                            });
                            if !can_extract {
                                ov.extract_frames = false;
                            }
                        }
                        ui.separator();

                        // --- file handling (Add vs Copy) ---
                        ui.label("File handling");
                        egui::ComboBox::from_id_salt("import_handling")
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
                                "Add references photos where they are; Copy first copies \
                                 them into a destination folder (e.g. off an SD card) and \
                                 catalogues the copies. Sources are never modified.",
                            );
                        if ov.copy {
                            ui.horizontal(|ui| {
                                if ui.button("📁 Destination…").clicked() {
                                    if let Some(dir) = platform::pick_folder() {
                                        ov.copy_dest = dir.display().to_string();
                                    }
                                }
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut ov.copy_dest)
                                    .hint_text("copy destination folder"),
                            );
                            ui.checkbox(&mut ov.dated, "Dated subfolders")
                                .on_hover_text(
                                    "Lay copies out as YYYY/YYYY-MM-DD/ by capture date",
                                );
                        }
                        ui.separator();

                        // --- selection summary + bulk toggles ---
                        let total = ov.rows.len();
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
                        ui.horizontal(|ui| {
                            if ui.button("Check all").clicked() {
                                for (c, checked) in &mut ov.rows {
                                    *checked = !c.already_imported;
                                }
                            }
                            if ui.button("Uncheck all").clicked() {
                                for (_, checked) in &mut ov.rows {
                                    *checked = false;
                                }
                            }
                        });
                        ui.separator();

                        ui.horizontal(|ui| {
                            let needs_dest = ov.copy && ov.copy_dest.trim().is_empty();
                            if ui
                                .add_enabled(
                                    selected > 0 && !import_busy && !needs_dest,
                                    egui::Button::new("Import"),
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
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                            }
                        });
                    });

                // --- thumbnail grid ---
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    if let Some(e) = &ov.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, format!("scan failed: {e}"));
                        return;
                    }
                    if ov.rows.is_empty() {
                        ui.centered_and_justified(|ui| {
                            ui.label(if ov.scanned {
                                "No supported photos found in this folder."
                            } else {
                                "Choose a folder to scan for photos."
                            })
                        });
                        return;
                    }
                    // Budget fresh thumbnail decodes per frame so a big folder
                    // fills in progressively instead of stalling the UI.
                    let mut budget = IMPORT_THUMB_BUDGET;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (cand, checked) in &mut ov.rows {
                                import_cell(ui, ctx, images, cand, checked, &mut budget);
                            }
                        });
                    });
                    if budget == 0 {
                        // More thumbs may still be pending — keep painting.
                        ctx.request_repaint();
                    }
                });
            });

        if pick {
            if let Some(dir) = platform::pick_folder() {
                ov.dir = dir.display().to_string();
                rescan = true;
            }
        }
        // The overlay borrow ends here; everything below needs all of `self`.
        if rescan {
            self.import_flow.rescan(&self.session.catalog);
        }
        if do_import {
            // Take only on the paths that close the dialog, so the overlay is
            // consumed exactly when it stops being open.
            if let Some(ov) = self.import_flow.overlay.take() {
                self.import_checked(ctx, &ov);
            }
        } else if !keep_open || cancel {
            self.import_flow.overlay = None;
        }
    }

    /// Open the export overlay for `id`, seeded with default options.
    /// The photos an export acts on: the whole multi-selection, or the active
    /// photo alone when nothing else is selected (mirrors [`Self::delete_targets`]).
    pub(crate) fn export_targets(&self) -> Vec<AssetId> {
        let sel = self.session.selection();
        if !sel.is_empty() {
            sel.to_vec()
        } else {
            self.session.active_id().into_iter().collect()
        }
    }

    pub(crate) fn open_export_dialog(&mut self) {
        self.open_export_dialog_for(self.export_targets());
    }

    /// Open the export dialog for an explicit set of ids (the right-click
    /// menu's resolved target — #322) rather than reading the live selection
    /// via [`export_targets`]. This keeps a context-menu Export on an
    /// unselected photo from clobbering an existing multi-selection the way
    /// selecting `ids` first would; [`export_settings_for`] still resolves
    /// live-vs-saved settings correctly either way since it keys off
    /// `active_id`, which this never touches.
    pub(crate) fn open_export_dialog_for(&mut self, ids: Vec<AssetId>) {
        if ids.is_empty() {
            return;
        }
        self.export_flow.dialog = Some(ExportDialog {
            assets: ids,
            quality: DEFAULT_JPEG_QUALITY,
        });
    }
}
