//! `impl RpeApp` methods for the filmstrip and photo navigation.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets. The crop overlay's interaction and painting live in
//! `ui_crop_interact.rs`, split out of this file for the same reason.

use super::*;
use crate::edited_thumb::Tile;
use crate::offscreen_cells::{Drawn, OffscreenCells};

impl RpeApp {
    /// Bottom strip of thumbnails in library order (Lightroom's filmstrip):
    /// click a cell to switch photos, ←/→ step through them (see
    /// [`Self::handle_keys`]), right-click for Copy / Reveal / Export /
    /// Delete via the same [`Self::thumb_context_menu`] the Library grid
    /// uses (#322). Shares the Library grid's thumbnail pool, and requests
    /// fresh thumbnails the same way it does: only for cells on screen, with
    /// decode on a worker thread so opening Develop on a large folder paints
    /// immediately instead of blocking on every decode (#427, #345). When the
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
        // The horizontal ScrollArea lays out every cell in the strip, not just
        // the ones on screen, so requests are gated on visibility exactly as
        // the Library grid does (`thumb_cell`). There is no per-frame budget:
        // decode runs on the thumbnail pool (#345), which bounds concurrency
        // itself, and the UI thread never blocks on it.
        //
        // Switching photos scrolls the active cell into view, and egui animates
        // that over several frames. Enqueueing during the animation spends pool
        // threads on cells the strip is sliding *past* — never displayed (#427).
        // The pool's stale-drop would eventually discard them, but only after
        // they had already displaced visible work, so the strip still waits for
        // the active cell to settle before bulk-loading; the active photo itself
        // is exempt below and is requested on the first frame. Read from the
        // last frame, since cells before the active one are laid out before its
        // position is known. With no active photo there is nothing to scroll
        // to, so loading proceeds immediately.
        let may_bulk_load = active.is_none() || self.preview_state.filmstrip().active_settled();
        let mut active_in_view = false;
        let cell = egui::vec2(thumb_height * 1.4, thumb_height);
        let cells = OffscreenCells::begin(ui.ctx(), "filmstrip", cell);
        let Ok(mut cells) = cells.lock() else { return };
        ui.scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, id) in items.iter().enumerate() {
                        let is_active = active == Some(*id);
                        if !is_active && cells.skip(ui, &items, index) {
                            continue;
                        }
                        let Some((name, rating, flag, label, version_count, edited)) =
                            self.assets.get(*id).map(|a| {
                                (
                                    a.display_name(),
                                    a.cull.rating,
                                    a.cull.flag,
                                    a.cull.label,
                                    a.versions.version_count,
                                    a.is_edited(),
                                )
                            })
                        else {
                            continue;
                        };
                        let (name, rating, flag, label, version_count) =
                            (&name, &rating, &flag, &label, &version_count);
                        let is_selected = self.session.is_selected(*id);
                        let mut busy = false;
                        let drawn = ui.vertical(|ui| {
                            let tint = thumb_tint(*flag);
                            // Where this cell's thumbnail is about to be
                            // laid out. Known ahead of the widget because the
                            // cell size is fixed, which is what lets the
                            // request decision below consult visibility
                            // *first*. `is_rect_visible(ui.max_rect())` is
                            // wrong here — these cells are not inside a sized
                            // `allocate_ui` the way the grid's are, so
                            // `max_rect` is not this cell's rect.
                            let cell_rect = egui::Rect::from_min_size(ui.cursor().min, cell);
                            let cell_visible = ui.clip_rect().intersects(cell_rect);
                            // The active photo is always requested: it's one
                            // file, it's the cell the user is looking at, and on
                            // the frame the strip first opens it hasn't been
                            // scrolled into view yet.
                            let enqueue = is_active || (may_bulk_load && cell_visible);
                            let mut hover = name.clone();
                            let resp = match crate::edited_thumb::tile(ui, self, *id, enqueue) {
                                Tile::Image(tex) => {
                                    let size = fit_size(tex.size_vec2(), cell);
                                    let mut img =
                                        egui::Image::new(SizedTexture::new(tex.id(), size))
                                            .maintain_aspect_ratio(true);
                                    if let Some(tint) = tint {
                                        img = img.tint(tint);
                                    }
                                    ui.add(egui::Button::image(img).selected(is_selected))
                                }
                                missing => {
                                    // A labelled cell keeps the strip navigable.
                                    let text = match missing {
                                        Tile::Unavailable { edited: true } => {
                                            hover = format!(
                                                "{name}: {}",
                                                crate::edited_thumb::UNAVAILABLE
                                            );
                                            "Unavailable".to_owned()
                                        }
                                        Tile::Loading if edited => "…".to_owned(),
                                        _ => truncate(name, 12),
                                    };
                                    ui.add_sized(
                                        cell,
                                        egui::Button::new(text).selected(is_selected),
                                    )
                                }
                            }
                            .on_hover_text(hover);
                            paint_thumb_border(ui, resp.rect, thumb_border(*label));
                            if is_active {
                                // Fully inside the viewport, not merely
                                // touching it: a partly-visible active cell
                                // means the scroll animation is still running.
                                active_in_view = ui.clip_rect().contains_rect(resp.rect);
                                if self.preview_state.filmstrip().scrolled() != Some(*id) {
                                    resp.scroll_to_me(Some(egui::Align::Center));
                                    // Keep aiming until it arrives: cells drawn
                                    // for the first time on the way can change
                                    // size and move it.
                                    if active_in_view || resp.rect.width() > ui.clip_rect().width()
                                    {
                                        self.preview_state.filmstrip_mut().set_scrolled(Some(*id));
                                    }
                                }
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
                            busy = resp.has_focus() || resp.context_menu_opened();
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
                        let size = drawn.response.rect.size();
                        cells.drew(*id, Drawn { size, busy });
                    }
                });
            });
        });
        self.preview_state
            .filmstrip_mut()
            .set_active_settled(active_in_view);
        if !may_bulk_load && active_in_view {
            // This is the frame the scroll just settled on: bulk loading was
            // still deferred while laying it out, so drive one more frame to
            // start it rather than waiting for the user to move something.
            // Progress *after* that is driven by the pool — each worker nudges
            // the context as its decode lands (#345), so unlike the old
            // budgeted path this needs no "more work pending" repaint here.
            ui.ctx().request_repaint();
        }
    }

    /// Step the active photo by `delta` in library order (filmstrip arrows).
    /// The next frame's [`Self::sync_working`] swaps the edit buffer, undo
    /// history, and crop mode over to the new photo.
    pub(crate) fn navigate(&mut self, delta: isize) {
        if crate::v2_library::step(self, delta) {
            return;
        }
        if let Some(active) = self.session.active_id() {
            let visible = self.visible_asset_ids();
            if let Some(next) = neighbor(&visible, active, delta) {
                crate::v2_library::cursor::switch(self, next);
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

#[cfg(test)]
mod tests {
    use crate::a11y_harness::{click, launch};

    #[test]
    fn clicking_another_photo_moves_the_whole_develop_view_to_it() {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(3);
        app.session.select_single(ids[0]);
        let mut h = launch(app, false);
        click(&mut h, "Not now");
        click(&mut h, "2.arw");
        assert_eq!(h.state().session.active_id(), Some(ids[2]));
        assert_eq!(h.state().session.selection(), [ids[2]]);
    }
}
