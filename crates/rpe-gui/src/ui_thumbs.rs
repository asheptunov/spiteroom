//! `impl RpeApp` methods for the folder tree and thumbnail cells.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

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
                            let glyph = if collapsed { "▸" } else { "▾" };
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
    /// specific tile that was right-clicked; Copy/Export/Delete act on
    /// [`context_menu_targets`]`(id)` (the whole selection when `id` is part
    /// of it, otherwise just `id`), while Reveal and the relink entries
    /// always act on `id` itself — `reveal_asset` only ever opens one file,
    /// so a multi-target reveal wouldn't mean anything; this matches the
    /// Library menu's existing asymmetry (#229).
    pub(crate) fn thumb_context_menu(&mut self, ui: &mut egui::Ui, id: AssetId) {
        v2::menu(ui);
        let targets = self.context_menu_targets(id);
        if v2::enabled(ui.ctx()) {
            if self.session.module() == Module::Library && self.session.is_selected(id) {
                crate::v2_library::compare_button(self, ui);
            }
            if targets.len() == 1 && ui.button("Rename photo…").clicked() {
                crate::v2::rename::start(self, ui.ctx(), id);
                ui.close();
            }
            crate::transfer::menu(self, ui, id);
            crate::v2_library::albums::menu(self, ui, &targets);
        }
        if ui.button("Copy to folder...").clicked() {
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

    /// Render one grid thumbnail. Returns `true` when the tile was clicked;
    /// the caller applies the selection semantics (plain / Shift / Cmd+Ctrl)
    /// where the full visible order is available. `is_selected` drives the
    /// highlight so every multi-selected tile reads as selected.
    /// Render one grid thumbnail. Reports how the cell was activated: a
    /// single click only selects, a double-click also opens Develop (#191,
    /// Lightroom's grid behavior). Checked double-first since egui reports
    /// the second click as both `clicked` and `double_clicked`.
    pub(crate) fn thumb_cell(
        &mut self,
        ui: &mut egui::Ui,
        id: AssetId,
        is_selected: bool,
    ) -> Option<ThumbClick> {
        let cell_w = 210.0;
        let mut clicked = None;
        ui.allocate_ui(egui::vec2(cell_w, 200.0), |ui| {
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
                // Borrow `assets` and `thumbs` as separate fields rather than
                // taking a `&Path` argument the caller had to clone out of the
                // snapshot per cell per frame (#392). Disjoint field borrows
                // are fine inside one function body; it was only crossing a
                // `&mut self` call boundary that forced the old clone.
                let RpeApp { assets, thumbs, .. } = self;
                let (tex, pending) = match assets.get(id).map(|a| a.path.as_path()) {
                    None => (None, true),
                    Some(path) => {
                        let key = ThumbKey::Asset(id, path.to_path_buf());
                        // An off-screen cell reads the cache but never enqueues,
                        // so the pool spends its threads on the viewport. It
                        // still *shows* an already-decoded texture — dropping
                        // one back to a placeholder would be a visible
                        // regression on scroll-back.
                        thumbs.lookup(key, cell_visible)
                    }
                };
                let state = match (&tex, pending) {
                    (Some(_), _) => "",
                    (None, true) => ", loading",
                    (None, false) => ", no preview",
                };
                let response = if let Some(tex) = tex {
                    let size = fit_size(tex.size_vec2(), egui::vec2(cell_w, 150.0));
                    let mut img = egui::Image::new(SizedTexture::new(tex.id(), size))
                        .maintain_aspect_ratio(true);
                    if let Some(tint) = tint {
                        img = img.tint(tint);
                    }
                    ui.add(egui::Button::image(img).selected(is_selected))
                } else {
                    ui.add_sized(
                        egui::vec2(cell_w, 150.0),
                        egui::Button::new(if pending { "…" } else { "(no preview)" })
                            .selected(is_selected),
                    )
                };
                paint_thumb_border(ui, response.rect, border);
                let response = match &asset_info {
                    Some((flag, label, rating, _, name, _)) => {
                        let words = crate::thumb_names::describe(name, *label, *rating, *flag);
                        let spoken = format!("{words}{state}");
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                true,
                                is_selected,
                                &spoken,
                            )
                        });
                        if *label == ColorLabel::None {
                            response
                        } else {
                            response.on_hover_text(words)
                        }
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

                if let Some((flag, _, rating, is_edited, name, version_count)) = asset_info {
                    ui.label(truncate(&name, 26));
                    ui.horizontal(|ui| {
                        ui.label(stars(rating));
                        ui.label(flag_glyph(flag));
                        if is_edited {
                            ui.label("✎");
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
        clicked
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
