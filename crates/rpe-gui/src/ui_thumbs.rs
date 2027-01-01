//! `impl RpeApp` methods for the folder tree and thumbnail cells.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
use crate::edited_thumb::Tile;
use crate::offscreen_cells::{Drawn, GRID_CELL};

impl RpeApp {
    pub(crate) fn folders_section(&mut self, ui: &mut egui::Ui) {
        if !crate::v2::enabled(ui.ctx()) {
            ui.heading("Folders");
        }
        ui.add_space(4.0);
        let folders = rpe_catalog::folder_tree(self.assets.as_slice());

        // A folder shows a collapse triangle iff some node sits below it. Build
        // the set of ancestor paths up front rather than peeking the list order:
        // `folder_tree` sorts by path, and a sibling whose name sorts before the
        // path separator (e.g. "trip-2024" vs "trip/raw") can interleave between
        // a parent and its descendants, so adjacency is not a reliable
        // has-children signal — set membership is.
        let mut parents: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for folder in &folders {
            if let Some(path) = &folder.path {
                for ancestor in path.ancestors().skip(1) {
                    parents.insert(ancestor.to_path_buf());
                }
            }
        }

        egui::ScrollArea::vertical()
            .id_salt("folders_section")
            .show(ui, |ui| {
                for folder in &folders {
                    // Skip any folder living under a collapsed ancestor. Nested
                    // collapses are handled by checking every ancestor, not a
                    // single running prefix (descendants aren't contiguous).
                    let visible = folder.path.as_ref().is_none_or(|path| {
                        !path
                            .ancestors()
                            .skip(1)
                            .any(|a| self.settings_flow.settings.collapsed_folders.contains(a))
                    });
                    let openness = if crate::v2::enabled(ui.ctx()) && crate::v2::motion(ui.ctx()) {
                        ui.ctx().animate_bool_with_time(
                            ui.id().with(("folder row", &folder.path)),
                            visible,
                            if crate::v2::motion(ui.ctx()) {
                                0.15
                            } else {
                                0.
                            },
                        )
                    } else {
                        f32::from(visible)
                    };
                    if openness <= 0.0 {
                        continue;
                    }

                    let row = ui.horizontal(|ui| {
                        if openness < 1.0 {
                            ui.disable();
                            ui.multiply_opacity(openness);
                            let mut clip = ui.clip_rect();
                            clip.max.y = clip
                                .max
                                .y
                                .min(ui.cursor().top() + openness * ui.spacing().interact_size.y);
                            ui.set_clip_rect(clip);
                        }
                        ui.add_space(folder.depth as f32 * 14.0);

                        // Collapse/expand triangle for parent folders; leaves get
                        // an equal-width spacer so their labels stay aligned.
                        let has_children =
                            folder.path.as_ref().is_some_and(|p| parents.contains(p));
                        if has_children {
                            let path = folder.path.clone().expect("parent has a path");
                            let collapsed = self
                                .settings_flow
                                .settings
                                .collapsed_folders
                                .contains(&path);
                            let glyph = if collapsed { "⏵" } else { "⏷" };
                            let hint = if collapsed { "Expand" } else { "Collapse" };
                            let toggled = if crate::v2::enabled(ui.ctx()) {
                                let response = ui.add_sized(
                                    [FOLDER_TOGGLE_WIDTH, ui.spacing().interact_size.y],
                                    egui::Button::new("").frame(false),
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        format!("{hint} {}", folder.label),
                                    )
                                });
                                let angle = if crate::v2::motion(ui.ctx()) {
                                    ui.ctx().animate_bool_with_time(
                                        ui.id().with(("folder", &path)),
                                        !collapsed,
                                        if crate::v2::motion(ui.ctx()) {
                                            0.15
                                        } else {
                                            0.
                                        },
                                    )
                                } else {
                                    f32::from(!collapsed)
                                } * std::f32::consts::FRAC_PI_2;
                                let rotation = egui::emath::Rot2::from_angle(angle);
                                let c = response.rect.center();
                                let points = [
                                    egui::vec2(-2., -5.),
                                    egui::vec2(3., 0.),
                                    egui::vec2(-2., 5.),
                                ]
                                .map(|v| c + rotation * v);
                                ui.painter().add(egui::Shape::line(
                                    points.to_vec(),
                                    (1.7, ui.visuals().text_color()),
                                ));
                                response.on_hover_text(hint).clicked()
                            } else {
                                ui.add_sized(
                                    [FOLDER_TOGGLE_WIDTH, ui.spacing().interact_size.y],
                                    egui::Button::new(glyph).frame(false),
                                )
                                .on_hover_text(hint)
                                .clicked()
                            };
                            if toggled {
                                self.toggle_folder_collapsed(path);
                            }
                        } else {
                            ui.add_space(FOLDER_TOGGLE_WIDTH);
                        }

                        let target = LibraryFilter::Folder(folder.filter());
                        let selected = self.browse.library_filter() == Some(&target);
                        let recovery_available = folder_recovery_available(folder);
                        let mut label = format!("{} ({})", folder.label, folder.total_assets);
                        if recovery_available {
                            label.push_str(" !");
                        }
                        let hover = folder
                            .path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "Assets with no known parent folder".to_string());
                        let response = ui.selectable_label(selected, label).on_hover_text(hover);
                        if response.clicked() {
                            self.set_library_filter(Some(target));
                        }
                        let filter = folder.filter();
                        let hide_label = folder.label.clone();
                        let missing_path = folder.path.clone().filter(|_| recovery_available);
                        response.context_menu(|ui| {
                            v2::menu(ui);
                            if let Some(path) = &missing_path {
                                if ui.button("Find missing folder...").clicked() {
                                    ui.close();
                                    self.relink_missing_folder(path.clone());
                                }
                            }
                            if ui
                                .button(v2::destructive(ui, "Remove from catalog..."))
                                .on_hover_text(
                                    "Hide this folder from the library; edits are kept and \
                                     files on disk are untouched",
                                )
                                .clicked()
                            {
                                ui.close();
                                self.open_hide_folder_prompt(filter.clone(), hide_label.clone());
                            }
                        });
                    });
                    if openness < 1.0 {
                        ui.add_space(
                            (openness - 1.0)
                                * (row.response.rect.height() + ui.spacing().item_spacing.y),
                        );
                    }
                }
            });
    }

    /// The shared photo right-click menu — Copy to folder / Reveal / Export /
    /// Delete, plus the missing-photo relink entries — used by both the
    /// Library grid's [`thumb_cell`] and the Develop filmstrip's
    /// [`filmstrip`] so the two menus cannot drift apart (#322). `id` is the
    /// specific tile that was right-clicked; Copy/Export/Denoise/Delete act on
    /// [`context_menu_targets`]`(id)` (the whole selection when `id` is part
    /// of it, otherwise just `id`), while Reveal and the relink entries
    /// always act on `id` itself — `reveal_asset` only ever opens one file,
    /// so a multi-target reveal wouldn't mean anything; this matches the
    /// Library menu's existing asymmetry (#229).
    pub(crate) fn thumb_context_menu(&mut self, ui: &mut egui::Ui, id: AssetId) {
        v2::menu(ui);
        let targets = self.context_menu_targets(id);
        if targets.len() == 1 && ui.button("Rename photo…").clicked() {
            ui.close();
            crate::rename_flow::begin(self, ui.ctx(), id);
        }
        if v2::enabled(ui.ctx()) {
            if self.session.module() == Module::Library && self.session.is_selected(id) {
                crate::v2_library::compare_button(self, ui);
            }
            crate::transfer::menu(self, ui, id);
            crate::v2_library::albums::menu(self, ui, &targets);
        }
        crate::v2_library::shoots::photos(self, ui, &targets);
        let copy = egui::Button::new("Copy to folder...");
        let renaming = self.overlays.rename.is_busy();
        if ui
            .add_enabled(!self.overlays.copy.is_busy() && !renaming, copy)
            .on_disabled_hover_text(if renaming {
                "Wait for the current rename to finish"
            } else {
                "Wait for the current copy to finish"
            })
            .clicked()
        {
            ui.close();
            if let Some(dir) = platform::pick_folder() {
                self.copy_assets_to_folder(&targets, &dir);
            }
        }
        if ui.button("Reveal in file browser").clicked() {
            ui.close();
            self.reveal_asset(id);
        }
        if ui.button("Export...").clicked() {
            ui.close();
            self.open_export_dialog_for(targets.clone());
        }
        crate::denoise_selection::menu_button(self, ui, &targets);
        ui.separator();
        if ui.button(v2::destructive(ui, "Delete...")).clicked() {
            ui.close();
            self.open_delete_prompt_for(targets);
        }
        if self.asset(id).is_some_and(effective_missing) {
            ui.separator();
            if ui.button("Find missing photo...").clicked() {
                ui.close();
                self.relink_missing_asset_from_file(id);
            }
            if ui.button("Find missing folder...").clicked() {
                ui.close();
                self.relink_missing_asset_from_folder(id);
            }
        }
    }
    /// Render one grid thumbnail. Reports how the cell was activated: a
    /// single click only selects, a double-click also opens Develop (#191,
    /// Lightroom's grid behavior). Checked double-first since egui reports
    /// the second click as both `clicked` and `double_clicked`.
    pub(crate) fn thumb_cell(
        &mut self,
        ui: &mut egui::Ui,
        id: AssetId,
        is_selected: bool,
    ) -> (Option<ThumbClick>, Drawn) {
        let cell_w = GRID_CELL.x;
        let (mut clicked, mut busy) = (None, false);
        let cell = ui.allocate_ui(GRID_CELL, |ui| {
            ui.vertical(|ui| {
                // One lookup, reused below for the border/tint and the
                // caption row — `asset()` is a linear scan, so a thumbnail
                // must not pay for it twice per frame.
                let asset_info = self.asset(id).map(|a| {
                    (
                        a.cull.flag,
                        a.cull.label,
                        a.cull.rating,
                        a.is_edited(),
                        a.display_name(),
                        a.versions.version_count,
                    )
                });
                let tint = asset_info.as_ref().and_then(|(flag, ..)| thumb_tint(*flag));
                let border = asset_info
                    .as_ref()
                    .and_then(|(_, label, ..)| thumb_border(*label));
                // The wrapped layout still visits every cell in the scroll
                // area, but only *request* thumbnails that intersect the
                // viewport. Decode itself is off-thread now (#345), so this
                // gate is about priority rather than frame time: it is what
                // makes the pool spend its threads on what the user is looking
                // at instead of on cells scrolled past.
                let cell_visible = ui.is_rect_visible(ui.max_rect());
                // An off-screen cell reads the caches but never enqueues, so
                // workers stay on the viewport. It still *shows* a ready
                // texture, so scrolling back does not flash placeholders.
                let tile = crate::edited_thumb::tile(ui, self, id, cell_visible);
                let gone = crate::edited_thumb::gone(ui, self, id, cell_visible);
                let state = crate::thumb_names::state(&tile, gone);
                let picture = matches!(tile, Tile::Image(_));
                let response = match tile {
                    Tile::Image(tex) => {
                        let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, 150.0));
                        let mut img = egui::Image::new(SizedTexture::new(tex.id(), size))
                            .maintain_aspect_ratio(true);
                        if let Some(tint) = tint {
                            img = img.tint(tint);
                        }
                        ui.add(egui::Button::image(img).selected(is_selected))
                    }
                    missing => {
                        let text = match missing {
                            _ if gone => crate::thumbs::presence::GONE,
                            Tile::Unavailable { edited: true } => crate::edited_thumb::UNAVAILABLE,
                            Tile::Unavailable { edited: false } => "(no preview)",
                            _ => "…",
                        };
                        ui.add_sized(
                            egui::vec2(cell_w, 150.0),
                            egui::Button::new(text).selected(is_selected),
                        )
                    }
                };
                paint_thumb_border(ui, response.rect, border);
                if gone && picture {
                    crate::thumbs::presence::badge(ui, response.rect);
                }
                let response = match &asset_info {
                    Some((flag, label, rating, _, name, _)) => {
                        let words = crate::thumb_names::describe(name, *label, *rating, *flag);
                        crate::thumb_names::announce(response, words, state, is_selected, *label)
                    }
                    None => response,
                };
                clicked = if response.double_clicked() {
                    Some(ThumbClick::Double)
                } else if response.clicked() {
                    Some(ThumbClick::Single)
                } else {
                    None
                };
                // Every thumbnail gets Copy / Reveal / Export / Delete via the
                // shared helper (#322), which the Develop filmstrip's
                // `filmstrip` also calls so the two menus can't drift apart.
                response.context_menu(|ui| self.thumb_context_menu(ui, id));
                crate::app_driver::classic_grid::tile(ui, &response, id);
                busy = response.has_focus() || response.context_menu_opened();

                if let Some((flag, _, rating, is_edited, name, version_count)) = asset_info {
                    ui.label(truncate(&name, 26));
                    ui.horizontal(|ui| {
                        ui.label(stars(rating));
                        ui.label(flag_glyph(flag));
                        if is_edited {
                            ui.label("✏");
                        }
                        // Develop versions (#276) never appear as separate
                        // grid items — this compact count is the only trace
                        // of there being more than one.
                        if let Some(indicator) = version_count_indicator(version_count) {
                            ui.small(indicator)
                                .on_hover_text(format!("{version_count} Develop versions"));
                        }
                    });
                }
            });
        });
        let size = cell.response.rect.size();
        (clicked, Drawn { size, busy })
    }

    /// Apply a grid/filmstrip click to the selection, honoring modifiers:
    /// Cmd/Ctrl toggles one, Shift selects the range from the anchor, and a
    /// plain click selects one — opening it in Develop only when `open` (the
    /// grid's double-click; #191). `order` is the visible order used to
    /// resolve a Shift range.
    pub(crate) fn on_thumb_click(
        &mut self,
        ui: &egui::Ui,
        id: AssetId,
        order: &[AssetId],
        open: bool,
    ) {
        let mods = ui.input(|i| i.modifiers);
        if mods.command {
            self.session.toggle_selected(id);
        } else if mods.shift {
            self.session.select_range(order, id);
        } else {
            self.session.select_single(id);
            if open {
                self.session.enter_module(Module::Develop);
            }
        }
    }
}
