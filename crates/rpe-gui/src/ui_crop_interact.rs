//! `impl RpeApp` crop-overlay interaction and painting.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets. Split off `ui_filmstrip.rs`, which keeps the
//! filmstrip and photo navigation.

use super::*;

impl RpeApp {
    /// Drive and draw the crop overlay over the full-frame preview at
    /// `img_rect`: grab a resize handle, the rotate zone surrounding the
    /// crop, or a ruler line on press; reshape or straighten on drag; paint
    /// the dimmed margin / grid / handles; and show a keybinding hint. `bounds` is the whole central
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
        let gallery = crate::v2::enabled(ctx);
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
        // The crop interior now moves the rect, so panning the view under it
        // needs its own hold — Space by default, as in Lightroom (#417).
        // Gated on text focus like every other key binding (`handle_keys`):
        // the tag editor renders during crop mode, and the space bar in a
        // multi-word tag must not silently re-arm the canvas gesture.
        let pan_armed = !ctx.text_edit_focused()
            && ctx.input(|i| {
                self.settings_flow
                    .keymap
                    .action_active(InputContext::Crop, i, Action::PanDrag)
            });
        // Hold to freeze the crop's current proportions mid-drag (#416). Read
        // every frame, not latched at press: the whole point is arming and
        // releasing it partway through a drag.
        let constrain_armed = ctx.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::ConstrainAspect, i.modifiers)
        });
        if resp.drag_started() {
            // Pick from the *press* point, not `interact_pointer_pos()`: by the
            // time a drag registers the pointer has already moved past egui's
            // drag threshold, which would miss the handle it was pressed on
            // (the hover cursor and the grab must agree on the same spot).
            edit.active = ctx.input(|i| i.pointer.press_origin()).map(|p| {
                if pan_armed {
                    // Wins over every zone: the hold is how you reach the view
                    // when the crop rect covers the spot you want to drag.
                    CropDrag::Pan
                } else if ruler_armed && img_rect.contains(p) {
                    CropDrag::Ruler {
                        start: p,
                        current: p,
                    }
                } else if let Some(h) = crop::pick_handle(img_rect, &edit.crop, p) {
                    CropDrag::Resize {
                        handle: h,
                        shift_k: None,
                    }
                } else {
                    // Everything outside the crop the resize handles don't
                    // claim — dimmed margin and gutter alike — rotates. The
                    // interior is claimed by `pick_handle` above, as
                    // `Handle::Move`.
                    let center = crop::crop_screen_rect(img_rect, &edit.crop).center();
                    CropDrag::Rotate {
                        base: edit.crop,
                        start_ptr: crop_rotate::pointer_angle(center, p),
                    }
                }
            });
        }
        // A pan drags the view, not the crop-edit state, so it's applied
        // outside `edit`'s borrow.
        let mut pan_delta = None;
        let mut paint_rect = img_rect;
        if resp.dragged() {
            match edit.active {
                Some(CropDrag::Resize { handle: h, shift_k }) => {
                    // Latch the Shift ratio on the frame the modifier goes
                    // down and hold it until release (#416). Two cases never
                    // latch: a padlocked ratio owns the drag outright, and
                    // `Move` only translates, so a ratio there would be dead
                    // state relying on `crop::drag`'s early return to stay
                    // harmless.
                    let constrains = constrain_armed && !edit.locked && h != crop::Handle::Move;
                    let mut shift_k = match (constrains, shift_k) {
                        (false, _) => None,
                        (true, Some(k)) => Some(k),
                        (true, None) => Some(edit.crop.width / edit.crop.height),
                    };

                    let d = resp.drag_delta();
                    let mut dx = d.x / img_rect.width();
                    let mut dy = d.y / img_rect.height();
                    // Whenever *any* ratio is in force, a corner tracks the
                    // absolute pointer rather than the per-frame delta: the
                    // ratio projection discards the pointer's off-axis
                    // component each frame, so accumulated deltas let the
                    // corner drift away from the cursor — and the flip test
                    // below would never see the pointer actually cross the
                    // diagonal. True of the Shift constraint exactly as it is
                    // of the padlock.
                    if (edit.locked || shift_k.is_some()) && h.is_corner() {
                        if let Some(p) = resp.interact_pointer_pos() {
                            let (mx, my) = h.anchor(&edit.crop);
                            dx = (p.x - img_rect.left()) / img_rect.width() - mx;
                            dy = (p.y - img_rect.top()) / img_rect.height() - my;
                        }
                    }
                    // Drag-to-flip: crossing the square diagonal on a corner
                    // swaps the ratio to its reciprocal, matching Lightroom.
                    // A held ratio can also flip in the preview workspace.
                    let pixel_ratio = if edit.locked {
                        Some(edit.ratio.pixel_ratio(aspect))
                    } else {
                        shift_k.filter(|_| gallery).map(|k| k * aspect)
                    };
                    if pixel_ratio.is_some_and(|ratio| {
                        (ratio - 1.).abs() > 0.001
                            && crop::flip_crossed(&edit.crop, h, dx, dy, aspect, ratio)
                    }) {
                        if edit.locked {
                            edit.ratio = edit.ratio.flipped();
                        } else {
                            shift_k = shift_k.map(|k| 1. / (k * aspect * aspect));
                        }
                    }
                    edit.active = Some(CropDrag::Resize { handle: h, shift_k });
                    // The padlock's preset if locked, else whatever Shift
                    // latched — the same resolver either way, differing only
                    // in where the ratio came from.
                    let k = if edit.locked {
                        Some(edit.ratio.normalized(aspect))
                    } else {
                        shift_k
                    };
                    if gallery && h == crop::Handle::Move {
                        let old = edit.crop;
                        edit.crop = crop::move_clamped(old, -dx, -dy, aspect);
                        crate::ui_preview::framing::move_image(ctx, old, edit.crop);
                        paint_rect = img_rect.translate(
                            egui::vec2(old.x - edit.crop.x, old.y - edit.crop.y) * img_rect.size(),
                        );
                    } else {
                        edit.crop = crop::drag(edit.crop, h, dx, dy, k, aspect);
                    }
                }
                Some(CropDrag::Rotate { base, start_ptr }) => {
                    if let Some(p) = resp.interact_pointer_pos() {
                        // The image follows the pointer: its sweep about the crop
                        // center reads directly as the angle change.
                        let center = crop::crop_screen_rect(img_rect, &base).center();
                        let sweep = crop_rotate::angle_delta(
                            start_ptr,
                            crop_rotate::pointer_angle(center, p),
                        );
                        let angle = (base.angle + sweep)
                            .clamp(-crop_rotate::MAX_STRAIGHTEN, crop_rotate::MAX_STRAIGHTEN);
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
            if gallery {
                crate::ui_preview::framing::pan(ctx, delta);
                ctx.request_repaint();
            } else {
                self.preview_state.zoom_mut().pan(delta);
            }
        }
        if resp.drag_stopped() {
            if let Some(CropDrag::Ruler { start, current }) = edit.active {
                if let Some(correction) = crop_rotate::ruler_correction(start, current) {
                    let angle = (edit.crop.angle + correction)
                        .clamp(-crop_rotate::MAX_STRAIGHTEN, crop_rotate::MAX_STRAIGHTEN);
                    edit.crop = crop::fit_angle(edit.crop, angle, aspect);
                }
            }
            edit.active = None;
        }
        // Cursor affordance for whatever a press would grab. The crop interior
        // and its handles get the matching resize/move cursor; everywhere else
        // outside the crop rotates, and rotation has no OS cursor, so there
        // (and mid-rotation) the pointer is hidden and the arc glyph painted
        // below stands in for it.
        let rotating = matches!(edit.active, Some(CropDrag::Rotate { .. }));
        let panning = matches!(edit.active, Some(CropDrag::Pan));
        // A gesture is latched at `drag_started`, so mid-drag the *latched*
        // one decides the cursor: arming or releasing the pan hold partway
        // through a move must not make the cursor describe a different drag
        // than the one actually running.
        let dragging = edit.active.is_some();
        let mut rotate_glyph_at = rotating.then(|| resp.interact_pointer_pos()).flatten();
        if let Some(p) = resp.hover_pos() {
            let icon = if rotating {
                Some(egui::CursorIcon::None)
            } else if panning {
                Some(egui::CursorIcon::Grabbing)
            } else if pan_armed && !dragging {
                Some(egui::CursorIcon::Grab)
            } else if ruler_armed && img_rect.contains(p) {
                Some(egui::CursorIcon::Crosshair)
            } else if let Some(h) = crop::pick_handle(img_rect, &edit.crop, p) {
                Some(crop::cursor_for(h))
            } else if let Some(CropDrag::Resize { handle, .. }) = edit.active {
                // A latched resize keeps its own cursor once the pointer
                // leaves what `pick_handle` claims — clamping at the minimum
                // extent strands the pointer outside the rect, and the
                // gesture running is still a resize, not a rotate.
                Some(crop::cursor_for(handle))
            } else if dragging {
                // Likewise any other latched gesture (a ruler line drawn past
                // the image): leave its cursor alone rather than hiding the
                // pointer and painting a rotate glyph over it.
                None
            } else {
                // Mirrors the press chain: outside the crop rotates, so the
                // glyph stands in for the pointer there.
                rotate_glyph_at = Some(p);
                Some(egui::CursorIcon::None)
            };
            if let Some(icon) = icon {
                ui.output_mut(|o| o.cursor_icon = icon);
            }
        }

        let straightening = matches!(
            edit.active,
            Some(CropDrag::Rotate { .. } | CropDrag::Ruler { .. })
        );
        crop::paint(
            ui.painter(),
            paint_rect,
            &edit.crop,
            bounds,
            straightening,
            !gallery,
        );
        if let Some(CropDrag::Ruler { start, current }) = edit.active {
            ui.painter().line_segment(
                [start, current],
                egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
            );
        }
        if let Some(p) = rotate_glyph_at {
            let center = crop::crop_screen_rect(img_rect, &edit.crop).center();
            // Clipped to the crop area: the rotate zone reaches the very edge
            // of `bounds` now, and the glyph extends ~21px past the pointer,
            // so an unclipped painter would bleed the arc onto the sidebar.
            let painter = ui.painter().with_clip_rect(bounds);
            crop_rotate::paint_rotate_cursor(&painter, center, p);
        }

        if gallery {
            return;
        }
        // Only advertise flip when the active ratio can actually flip; append
        // the live angle readout while straightened.
        let mut hint = String::from(
            "Crop  ·  drag to adjust  ·  rotate just outside  ·  modifier-drag to straighten",
        );
        // The interior drags the crop now, so the pan gesture has no on-screen
        // affordance of its own — name its key here or it is undiscoverable
        // (#417). Reads the live binding, so a rebind stays honest.
        if let Some(key) = self
            .settings_flow
            .keymap
            .binding_label(InputContext::Crop, Action::PanDrag)
        {
            hint.push_str(&format!("  ·  hold {key} to pan"));
        }
        // Same reasoning as the pan hold: a modifier gesture has no on-screen
        // affordance, so name the live binding or it is undiscoverable (#416).
        // Only while freeform — a padlocked ratio ignores it.
        if !edit.locked {
            if let Some(key) = self
                .settings_flow
                .keymap
                .gesture_label(MouseGesture::ConstrainAspect)
            {
                hint.push_str(&format!("  ·  hold {key} to keep proportions"));
            }
        }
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
