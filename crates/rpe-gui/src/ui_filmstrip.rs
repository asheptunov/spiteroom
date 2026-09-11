//! `impl RpeApp` methods for the filmstrip and photo navigation.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets. The crop overlay's interaction and painting live in
//! `ui_crop_interact.rs`, split out of this file for the same reason.

use super::*;

impl RpeApp {
    /// Bottom strip of thumbnails in library order (Lightroom's filmstrip):
    /// click a cell to switch photos, ←/→ step through them (see
    /// [`Self::handle_keys`]), right-click for Copy / Reveal / Export /
    /// Delete via the same [`Self::thumb_context_menu`] the Library grid
    /// uses (#322). Reuses the Library grid's lazily-cached thumbs. When the
    /// active photo changes — keys, a cell click, or the grid — the strip
    /// scrolls it into view once.
    pub(crate) fn filmstrip(&mut self, ui: &mut egui::Ui) {
        // See `library_view`: pump here too so a filmstrip-only harness (and
        // Develop, which draws no grid) still drives the decode pool.
        self.thumbs.pump(&ui.ctx().clone());
        let active = self.session.active_id();
        // Ids only. This used to snapshot a `PathBuf` + display-name `String`
        // per visible asset per frame purely to escape the loop's `&mut self`;
        // each cell now re-reads the snapshot in O(1) instead (#392).
        let items = self.visible_asset_ids();
        // Shift-click range math must agree with the grid, so it reads the
        // same grouped/deduped order as `library_view` (#8) even though the
        // filmstrip itself always lays out flat by sort order — a range
        // selected in one view must mean the same photos in the other.
        let order = self.selection_order();
        let thumb_height = self.filmstrip_thumb_height();
        ui.scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for id in &items {
                        let Some((name, rating, flag, label, version_count)) =
                            self.assets.get(*id).map(|a| {
                                (
                                    a.display_name(),
                                    a.cull.rating,
                                    a.cull.flag,
                                    a.cull.label,
                                    a.versions.version_count,
                                )
                            })
                        else {
                            continue;
                        };
                        let (name, rating, flag, label, version_count) =
                            (&name, &rating, &flag, &label, &version_count);
                        let is_active = active == Some(*id);
                        let is_selected = self.session.is_selected(*id);
                        let cell = egui::vec2(thumb_height * 1.4, thumb_height);
                        ui.vertical(|ui| {
                            let tint = thumb_tint(*flag);
                            // The strip lays out every item in the filtered
                            // set, so without a gate entering Develop used to
                            // decode all of them on one frame — a hard freeze
                            // on a large filter (#345). Requesting only the
                            // visible cells bounds that to a viewport's worth.
                            let cell_visible = ui.is_rect_visible(ui.max_rect());
                            // Disjoint field borrows (see `thumb_cell`) so the
                            // path never has to be cloned out of the snapshot.
                            let RpeApp { assets, thumbs, .. } = self;
                            let tex = match assets.get(*id) {
                                Some(a) => {
                                    let key = ThumbKey::Asset(*id, a.path.clone());
                                    thumbs.lookup(key, cell_visible).0
                                }
                                None => None,
                            };
                            let resp = if let Some(tex) = tex {
                                let size = fit_size(tex.size_vec2(), cell);
                                let mut img = egui::Image::new(SizedTexture::new(tex.id(), size))
                                    .maintain_aspect_ratio(true);
                                if let Some(tint) = tint {
                                    img = img.tint(tint);
                                }
                                ui.add(egui::Button::image(img).selected(is_selected))
                            } else {
                                // No embedded preview — a labelled cell keeps
                                // the strip navigable all the same.
                                ui.add_sized(
                                    cell,
                                    egui::Button::new(truncate(name, 12)).selected(is_selected),
                                )
                            }
                            .on_hover_text(name);
                            paint_thumb_border(ui, resp.rect, thumb_border(*label));
                            if is_active && self.preview_state.filmstrip().scrolled() != Some(*id) {
                                resp.scroll_to_me(Some(egui::Align::Center));
                                self.preview_state.filmstrip_mut().set_scrolled(Some(*id));
                            }
                            // Already in Develop: a filmstrip click only ever
                            // needs to move the selection.
                            if resp.clicked() {
                                self.on_thumb_click(ui, *id, &order, false);
                            }
                            // Same shared Copy / Reveal / Export / Delete menu
                            // as the Library grid (#322) — right-clicking a
                            // selected filmstrip photo acts on the whole
                            // selection, an unselected one acts alone without
                            // disturbing it, via `context_menu_targets`.
                            resp.context_menu(|ui| self.thumb_context_menu(ui, *id));
                            // Rating stays visible at all times (#8 follow-up)
                            // rather than hover-only — it's the highest-value
                            // signal for culling from the filmstrip.
                            ui.horizontal(|ui| {
                                ui.label(stars(*rating));
                                ui.label(flag_glyph(*flag));
                                // Develop versions (#276) never appear as
                                // separate filmstrip items — this compact
                                // count is the only trace of there being more
                                // than one.
                                if let Some(indicator) = version_count_indicator(*version_count) {
                                    ui.small(indicator)
                                        .on_hover_text(format!("{version_count} Develop versions"));
                                }
                            });
                        });
                    }
                });
            });
        });
    }

    /// Step the active photo by `delta` in library order (filmstrip arrows).
    /// The next frame's [`Self::sync_working`] swaps the edit buffer, undo
    /// history, and crop mode over to the new photo.
    pub(crate) fn navigate(&mut self, delta: isize) {
        if let Some(active) = self.session.active_id() {
            let visible = self.visible_asset_ids();
            if let Some(next) = neighbor(&visible, active, delta) {
                self.session.set_active(next);
            }
        }
    }

    pub(crate) fn preview_wheel_navigation_delta(
        &mut self,
        input: &egui::InputState,
    ) -> Option<isize> {
        if input.modifiers.any() {
            self.preview_state.filmstrip_mut().reset_wheel_points();
            return None;
        }

        let mut steps = 0isize;
        let mut saw_point_event = false;
        for event in &input.events {
            let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if modifiers.any() || delta.y == 0.0 {
                continue;
            }
            match unit {
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                    steps += wheel_step_from_lines(delta.y);
                }
                egui::MouseWheelUnit::Point => {
                    saw_point_event = true;
                    *self.preview_state.filmstrip_mut().wheel_points_mut() -= delta.y;
                }
            }
        }

        if steps != 0 {
            self.preview_state.filmstrip_mut().reset_wheel_points();
            return Some(steps);
        }

        if saw_point_event {
            let steps =
                consume_point_wheel_steps(self.preview_state.filmstrip_mut().wheel_points_mut());
            if steps != 0 {
                return Some(steps);
            }
        }

        None
    }
}
