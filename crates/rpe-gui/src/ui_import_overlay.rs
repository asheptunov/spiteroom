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
        let thumbs = &mut self.thumbs;
        let import_busy = self.import_flow.importer.is_busy();
        let Some(ov) = self.import_flow.overlay.as_mut() else {
            return;
        };
        let mut keep_open = true;
        let mut do_import = false;
        let mut cancel = false;
        let mut rescan = false;
        let mut pick = false;
        let gallery = v2::enabled(ctx);
        let body = |ui: &mut egui::Ui| {
            // --- source row ---
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if gallery {
                        "Choose folder…"
                    } else {
                        "📂 Choose folder…"
                    })
                    .clicked()
                {
                    pick = true;
                }
                // Manual entry stays as the universal fallback (headless/
                // SSH, or platforms without a native picker).
                let resp = ui.add(
                    crate::v2::field(&mut ov.dir)
                        .hint_text("…or type a folder path")
                        .desired_width(if gallery {
                            (ui.available_width() - 92.).max(134.)
                        } else {
                            320.0
                        }),
                );
                if gallery && resp.changed() {
                    drop::reset(ctx);
                    ov.scanned = false;
                    ov.rows.clear();
                    ov.error = None;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    rescan = true;
                }
                if ui.button("Scan").clicked() {
                    rescan = true;
                }
            });
            if gallery {
                ui.add_space(10.);
            } else {
                ui.separator();
            }

            let mut options = |ui: &mut egui::Ui, ov: &mut ImportOverlay| {
                let before = ov.recursive;
                crate::v2::toggle(ui, &mut ov.recursive, "Include subfolders");
                if ov.recursive != before {
                    rescan = true;
                }
                if gallery {
                    ui.add_space(10.);
                } else {
                    ui.separator();
                }

                ui.strong("Burst files");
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
                            ui.selectable_value(&mut ov.rolls, RollPolicy::Skip, "skip roll files");
                        })
                        .response
                        .on_hover_text("Choose how many frames to import from each RAW burst.");

                    // Extraction only makes sense when unpacking every
                    // frame — First/Skip keep the container, so there's
                    // nothing to split.
                    let can_extract = ov.rolls == RollPolicy::Unpack;
                    ui.add_enabled_ui(can_extract, |ui| {
                        crate::v2::toggle(ui,&mut ov.extract_frames, "Extract each frame to its own file")
                            .on_hover_text(
                                "Save each frame as a separate DNG. This needs extra storage. When adding in place, Spiteroom moves the original burst to the Trash or Recycle Bin after verifying every frame. Copy keeps the original.",
                            );
                    });
                    if !can_extract {
                        ov.extract_frames = false;
                    }
                }
                if gallery {
                    ui.add_space(10.);
                } else {
                    ui.separator();
                }

                // --- file handling (Add vs Copy) ---
                ui.strong("File handling");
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
                                "Choose Add to keep photos in place or Copy to import copies from a new folder.",
                            );
                if ov.copy {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Destination…").clicked() {
                            if let Some(dir) = platform::pick_folder() {
                                ov.copy_dest = dir.display().to_string();
                            }
                        }
                    });
                    ui.add(
                        crate::v2::field(&mut ov.copy_dest).hint_text("copy destination folder"),
                    );
                    crate::v2::toggle(ui, &mut ov.dated, "Dated subfolders").on_hover_text(
                        "Organize copies by capture date in YYYY/YYYY-MM-DD folders",
                    );
                }
                if gallery {
                    ui.add_space(10.);
                } else {
                    ui.separator();
                }

                if gallery
                    && ov.extract_frames
                    && !ov.copy
                    && ov.rolls == rpe_catalog::RollPolicy::Unpack
                {
                    ui.small("After extraction, verified bursts move to the Trash or Recycle Bin. Choose Copy to keep the originals.");
                }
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
                ui.horizontal_wrapped(|ui| {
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
                if gallery {
                    ui.add_space(10.);
                } else {
                    ui.separator();
                }

                ui.horizontal_wrapped(|ui| {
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
                    cancel = if gallery {
                        dialog::cancel(ui)
                    } else {
                        ui.button("Cancel").clicked()
                    };
                });
            };
            let mut grid = |ui: &mut egui::Ui, ov: &mut ImportOverlay| {
                if let Some(e) = &ov.error {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        format!("Could not scan this folder. {e}"),
                    );
                    return;
                }
                if ov.rows.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(if ov.scanned {
                            "No supported photos found in this folder."
                        } else if gallery {
                            "Drop photos or folders here, or choose a folder."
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
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (cand, checked) in &mut ov.rows {
                            import_cell(ui, thumbs, cand, checked);
                        }
                    });
                });
            };
            if gallery {
                let rect = ui.available_rect_before_wrap();
                let (mut tiles, mut sidebar) = (rect, rect);
                if rect.width() < 520. {
                    tiles.max.y = rect.top() + rect.height() * 0.4;
                    sidebar.min.y = tiles.bottom() + 10.;
                } else {
                    sidebar.min.x = rect.right() - 292.;
                    tiles.max.x = sidebar.left() - 20.;
                }
                let mut controls = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(sidebar)
                        .id_salt("import choices"),
                );
                controls.set_clip_rect(ui.clip_rect().intersect(sidebar));
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut controls, |ui| options(ui, ov));
                let mut photos = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(tiles)
                        .id_salt("import photos"),
                );
                photos.set_clip_rect(ui.clip_rect().intersect(tiles));
                grid(&mut photos, ov);
            } else {
                egui::Panel::right("import_options")
                    .resizable(false)
                    .default_size(230.)
                    .show_inside(ui, |ui| options(ui, ov));
                egui::CentralPanel::default().show_inside(ui, |ui| grid(ui, ov));
            }
        };
        if gallery {
            keep_open = !ui_settings_overlay::page(ctx, "Import photos", body);
        } else {
            egui::Window::new("Import")
                .collapsible(false)
                .resizable(true)
                .default_size(ctx.content_rect().size() * 0.85)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .open(&mut keep_open)
                .show(ctx, body);
        }

        if pick {
            if let Some(dir) = platform::pick_folder() {
                drop::reset(ctx);
                ov.dir = dir.display().to_string();
                rescan = true;
            }
        }
        // The overlay borrow ends here; everything below needs all of `self`.
        if rescan && (!gallery || !drop::rescan(ctx, &self.session.catalog, ov)) {
            self.import_flow.rescan(&self.session.catalog);
        }
        if gallery && (do_import || cancel || !keep_open) {
            drop::reset(ctx);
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
