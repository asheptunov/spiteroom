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
    /// uses (#322). Reuses the Library grid's lazily-cached thumbs, and
    /// decodes fresh ones the same way it does: only for cells on screen, at
    /// most [`FILMSTRIP_THUMB_BUDGET`] per frame, so opening Develop on a large
    /// folder paints immediately instead of blocking on every decode (#427).
    /// When the active photo changes — keys, a cell click, or the grid — the
    /// strip scrolls it into view once.
    pub(crate) fn filmstrip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
        // Decoding a thumbnail is synchronous (embedded JPEG, or a render from
        // RAW), and the horizontal ScrollArea lays out every cell in the strip
        // — not just the ones on screen. So cap fresh decodes per frame and
        // skip offscreen cells entirely, exactly as the Library grid does
        // (`thumb_cell`). Without this, the first Develop frame decoded every
        // visible photo before it could paint (#427).
        let mut thumb_budget = FILMSTRIP_THUMB_BUDGET;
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
                            // Where this cell's thumbnail is about to be laid
                            // out. Known ahead of the widget because the cell
                            // size is fixed, which is what lets the decode
                            // decision below consult visibility *first* — the
                            // grid gets the same answer from
                            // `is_rect_visible` inside its sized
                            // `allocate_ui`.
                            let cell_rect = egui::Rect::from_min_size(ui.cursor().min, cell);
                            let cell_visible = ui.clip_rect().intersects(cell_rect);
                            // Disjoint field borrows (see `thumb_cell`) so the
                            // path never has to be cloned out of the snapshot.
                            let RpeApp { assets, images, .. } = self;
                            // Cached thumbs are free; only a *fresh* decode
                            // draws on the budget, and only for a cell the
                            // user can actually see. A skipped cell falls
                            // through to the labelled-button branch and fills
                            // in on a later frame.
                            let tex = match assets.get(*id).map(|a| a.path.as_path()) {
                                None => None,
                                Some(path) => {
                                    if images.thumb_cached(*id, path) {
                                        images.thumb(ctx, *id, path)
                                    } else if is_active {
                                        // The active photo always decodes: it's
                                        // one file, it's the cell the user is
                                        // looking at, and on the frame the
                                        // strip first opens it hasn't been
                                        // scrolled into view yet, so a
                                        // visibility test would skip precisely
                                        // the most important thumbnail.
                                        images.thumb(ctx, *id, path)
                                    } else if cell_visible && thumb_budget > 0 {
                                        thumb_budget -= 1;
                                        images.thumb(ctx, *id, path)
                                    } else {
                                        None
                                    }
                                }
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
        if thumb_budget == 0 {
            // More uncached thumbnails may be on screen. Ask for another frame
            // so the strip fills in without needing user input, the same way
            // the Library grid progresses.
            ctx.request_repaint();
        }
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
