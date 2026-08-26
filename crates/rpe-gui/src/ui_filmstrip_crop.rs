//! `impl RpeApp` methods for filmstrip, navigation and crop interaction painting.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Bottom strip of thumbnails in library order (Lightroom's filmstrip):
    /// click a cell to switch photos, ←/→ step through them (see
    /// [`Self::handle_keys`]), right-click for Copy / Reveal / Export /
    /// Delete via the same [`Self::thumb_context_menu`] the Library grid
    /// uses (#322). Reuses the Library grid's lazily-cached thumbs. When the
    /// active photo changes — keys, a cell click, or the grid — the strip
    /// scrolls it into view once.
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
                            // Disjoint field borrows (see `thumb_cell`) so the
                            // path never has to be cloned out of the snapshot.
                            let RpeApp { assets, images, .. } = self;
                            let tex = match assets.get(*id) {
                                Some(a) => images.thumb(ctx, *id, &a.path),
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

    /// Drive and draw the crop overlay over the full-frame preview at
    /// `img_rect`: grab a resize handle, corner rotate zone, or ruler line on
    /// press; reshape or straighten on drag; paint the dimmed margin / grid /
    /// handles; and show a keybinding hint. `bounds` is the whole central
    /// area — the dim covers it because a straightened preview is drawn
    /// rotated and pokes outside `img_rect`.
    pub(crate) fn crop_interact_and_paint(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        bounds: egui::Rect,
    ) {
        // Borrow the `canvas` field directly rather than through
        // `crop_edit_mut`, which borrows all of `self`: this body holds the
        // crop session live while also reading `self.settings_flow.keymap` and
        // calling `self.preview_state.zoom().pan`. Field-level borrows keep those disjoint,
        // exactly as they were when the payload was its own field — no clone
        // of `CropEdit` is needed to escape the borrow.
        let Some(edit) = self.canvas.crop_mut() else {
            return;
        };
        // Refresh the cached preview aspect so the sidebar ratio controls (which
        // run earlier in the frame) have it on the next frame.
        edit.img_aspect = img_rect.width() / img_rect.height();
        let aspect = edit.img_aspect;

        let resp = ui.interact(
            bounds,
            ui.id().with("crop_area"),
            egui::Sense::click_and_drag(),
        );
        // The configured ruler gesture draws a line along something that should
        // be level (or plumb) instead of grabbing the rect.
        let ruler_armed = ctx.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::RulerStraighten, i.modifiers)
        });
        if resp.drag_started() {
            // Pick from the *press* point, not `interact_pointer_pos()`: by the
            // time a drag registers the pointer has already moved past egui's
            // drag threshold, which would miss the handle it was pressed on
            // (the hover cursor and the grab must agree on the same spot).
            edit.active = ctx.input(|i| i.pointer.press_origin()).map(|p| {
                if ruler_armed && img_rect.contains(p) {
                    CropDrag::Ruler {
                        start: p,
                        current: p,
                    }
                } else if let Some(h) = crop::pick_handle(img_rect, &edit.crop, p) {
                    CropDrag::Resize(h)
                } else if crop::pick_rotate(img_rect, &edit.crop, p) {
                    let center = crop::crop_screen_rect(img_rect, &edit.crop).center();
                    CropDrag::Rotate {
                        base: edit.crop,
                        start_ptr: crop::pointer_angle(center, p),
                    }
                } else {
                    // Empty/dimmed space, or the crop interior off the
                    // move-anchor: pans the (possibly zoomed) view instead of
                    // moving the rect.
                    CropDrag::Pan
                }
            });
        }
        // A pan drags the view, not the crop-edit state, so it's applied
        // outside `edit`'s borrow.
        let mut pan_delta = None;
        if resp.dragged() {
            match edit.active {
                Some(CropDrag::Resize(h)) => {
                    let d = resp.drag_delta();
                    let mut dx = d.x / img_rect.width();
                    let mut dy = d.y / img_rect.height();
                    if edit.locked {
                        // A locked corner tracks the absolute pointer, not the
                        // per-frame delta: the ratio projection discards the
                        // pointer's off-axis component each frame, so accumulated
                        // deltas let the corner drift away from the cursor — and
                        // the flip test below would never see the pointer actually
                        // cross the diagonal.
                        if h.is_corner() {
                            if let Some(p) = resp.interact_pointer_pos() {
                                let (mx, my) = h.anchor(&edit.crop);
                                dx = (p.x - img_rect.left()) / img_rect.width() - mx;
                                dy = (p.y - img_rect.top()) / img_rect.height() - my;
                            }
                        }
                        // Drag-to-flip: crossing the square diagonal on a corner
                        // swaps the ratio to its reciprocal, matching Lightroom.
                        if edit.ratio.is_flippable()
                            && crop::flip_crossed(
                                &edit.crop,
                                h,
                                dx,
                                dy,
                                aspect,
                                edit.ratio.pixel_ratio(aspect),
                            )
                        {
                            edit.ratio = edit.ratio.flipped();
                        }
                    }
                    let k = edit.locked.then(|| edit.ratio.normalized(aspect));
                    edit.crop = crop::drag(edit.crop, h, dx, dy, k, aspect);
                }
                Some(CropDrag::Rotate { base, start_ptr }) => {
                    if let Some(p) = resp.interact_pointer_pos() {
                        // The image follows the pointer: its sweep about the crop
                        // center reads directly as the angle change.
                        let center = crop::crop_screen_rect(img_rect, &base).center();
                        let sweep = crop::angle_delta(start_ptr, crop::pointer_angle(center, p));
                        let angle =
                            (base.angle + sweep).clamp(-crop::MAX_STRAIGHTEN, crop::MAX_STRAIGHTEN);
                        edit.crop = crop::fit_angle(base, angle, aspect);
                    }
                }
                Some(CropDrag::Ruler { start, .. }) => {
                    if let Some(p) = resp.interact_pointer_pos() {
                        edit.active = Some(CropDrag::Ruler { start, current: p });
                    }
                }
                Some(CropDrag::Pan) => pan_delta = Some(resp.drag_delta()),
                None => {}
            }
        }
        if let Some(delta) = pan_delta {
            self.preview_state.zoom_mut().pan(delta);
        }
        if resp.drag_stopped() {
            if let Some(CropDrag::Ruler { start, current }) = edit.active {
                if let Some(correction) = crop::ruler_correction(start, current) {
                    let angle = (edit.crop.angle + correction)
                        .clamp(-crop::MAX_STRAIGHTEN, crop::MAX_STRAIGHTEN);
                    edit.crop = crop::fit_angle(edit.crop, angle, aspect);
                }
            }
            edit.active = None;
        }
        // Cursor affordance for whatever a press would grab. Rotation has no
        // OS cursor, so in a rotate zone (and mid-rotation) the pointer is
        // hidden and the arc glyph painted below stands in for it. Elsewhere
        // in the dimmed margin or unclaimed interior, a pan is on offer —
        // matching the ordinary (non-crop) develop view's grab cursor.
        let rotating = matches!(edit.active, Some(CropDrag::Rotate { .. }));
        let panning = matches!(edit.active, Some(CropDrag::Pan));
        let mut rotate_glyph_at = rotating.then(|| resp.interact_pointer_pos()).flatten();
        if let Some(p) = resp.hover_pos() {
            let icon = if rotating {
                Some(egui::CursorIcon::None)
            } else if ruler_armed && img_rect.contains(p) {
                Some(egui::CursorIcon::Crosshair)
            } else if let Some(h) = crop::pick_handle(img_rect, &edit.crop, p) {
                Some(crop::cursor_for(h))
            } else if crop::pick_rotate(img_rect, &edit.crop, p) {
                rotate_glyph_at = Some(p);
                Some(egui::CursorIcon::None)
            } else if panning {
                Some(egui::CursorIcon::Grabbing)
            } else {
                Some(egui::CursorIcon::Grab)
            };
            if let Some(icon) = icon {
                ui.output_mut(|o| o.cursor_icon = icon);
            }
        }

        let straightening = matches!(
            edit.active,
            Some(CropDrag::Rotate { .. } | CropDrag::Ruler { .. })
        );
        crop::paint(ui.painter(), img_rect, &edit.crop, bounds, straightening);
        if let Some(CropDrag::Ruler { start, current }) = edit.active {
            ui.painter().line_segment(
                [start, current],
                egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
            );
        }
        if let Some(p) = rotate_glyph_at {
            let center = crop::crop_screen_rect(img_rect, &edit.crop).center();
            crop::paint_rotate_cursor(ui.painter(), center, p);
        }

        // Only advertise flip when the active ratio can actually flip; append
        // the live angle readout while straightened.
        let mut hint = String::from(
            "Crop  ·  drag to adjust  ·  rotate outside corners  ·  modifier-drag to straighten",
        );
        if edit.ratio.is_flippable() {
            hint.push_str("  ·  flip available");
        }
        hint.push_str("  ·  apply or cancel from the crop controls");
        if edit.crop.angle != 0.0 {
            hint.push_str(&format!("  ·  {:+.2}°", edit.crop.angle));
        }
        egui::Area::new(egui::Id::new("crop_hint"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(hint);
                });
            });
    }
}
