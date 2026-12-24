//! `impl RpeApp` methods for the develop preview image painter.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
use crate::develop_preview::native;
#[path = "ui_preview_framing.rs"]
pub(crate) mod framing;
pub(crate) fn photo_rect(ctx: &egui::Context) -> Option<egui::Rect> {
    ctx.data(|d| d.get_temp(egui::Id::new("gallery current photo")))
}

use framing::popup_owns_gesture;

impl RpeApp {
    /// Draw the develop preview and the zoom readout strip beneath it. The
    /// image sits under the zoom/pan view state, laid out manually (rather
    /// than centered_and_justified) so the exact on-screen rect is always
    /// known. Interactions match Lightroom's: a click toggles fit ↔ zoom into
    /// the clicked point, dragging pans a zoomed image, and Ctrl+scroll (or
    /// pinch) zooms about the pointer. Crop mode instead pins the view to fit
    /// — its overlay maps the crop rect and handles onto the fitted rect —
    /// and owns the pointer.
    #[cfg(test)]
    pub(crate) fn preview_image(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame: PreviewFrame<'_>,
    ) {
        self.paint_photo(false, ui, ctx, frame);
    }

    pub(crate) fn paint_photo(
        &mut self,
        gallery: bool,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame: PreviewFrame<'_>,
    ) {
        let PreviewFrame {
            full,
            after_tex,
            before_tex,
            compare,
            clip_source,
            clip_generation,
        } = frame;
        let cropping = self.crop_edit().is_some();
        let masking = self.mask_edit().is_some();
        let mask_before = masking && compare.display() == DisplayImage::Before;
        // Crop and masking both take the pointer for their own overlay; the
        // ordinary pan/click/zoom gesture set is theirs to supersede.
        let tool_owns_pointer = cropping || masking;
        let mut avail = ui.available_size();
        if !gallery {
            avail.y = (avail.y - ZOOM_BAR_HEIGHT).max(0.0);
        }
        let popup = gallery && popup_owns_gesture(ctx);
        let sense = if tool_owns_pointer || popup {
            egui::Sense::hover()
        } else {
            // Zoom and pan have keys of their own, so no Tab stop.
            egui::Sense::CLICK | egui::Sense::DRAG
        };
        let (inner, _) = ui.allocate_exact_size(avail, egui::Sense::hover());
        let expand = gallery
            && (cropping
                || masking
                || (!self.preview_state.zoom().is_fit()
                    && compare.shell != ComparisonShell::Split));
        let area = if expand {
            ctx.content_rect().intersect(ui.clip_rect())
        } else {
            inner
        };
        let resp = ui.interact(area, ui.id().with("photo canvas"), sense);
        if gallery && !tool_owns_pointer {
            if let Some(id) = self.session.active_id() {
                resp.context_menu(|ui| crate::v2_develop::resets::photo_menu(self, ui, id));
            }
        }

        let ppp = ctx.pixels_per_point();
        let last_window = self.preview_state.zoom().visible_window();

        // Gestures first, against the geometry cached at the last paint, so
        // this frame's rect already reflects this frame's pan/zoom. In crop or
        // masking mode `resp` is hover-only (the tool overlay owns the
        // drag/click pointer below), but Ctrl+scroll still zooms about the
        // pointer — the rest of the non-tool gesture set (click-to-toggle,
        // drag-to-pan, the zoom/grab cursor) is superseded by the tool's own
        // handling.
        if gallery && !popup && crate::v2_develop::picker::pick(self, ctx, &resp) {
            // The neutral picker owns this gesture.
        } else if tool_owns_pointer {
            if !popup {
                self.zoom_on_scroll(ui, &resp);
            }
        } else if !popup {
            let dragging = resp.dragged_by(egui::PointerButton::Primary);
            match compare.shell {
                ComparisonShell::Single => {
                    if dragging {
                        self.preview_state.zoom_mut().pan(resp.drag_delta());
                    }
                    if resp.clicked()
                        && (!gallery
                            || resp.interact_pointer_pos().is_some_and(|p| {
                                photo_rect(ctx).is_some_and(|rect| rect.contains(p))
                            }))
                    {
                        self.preview_state
                            .zoom_mut()
                            .toggle(resp.interact_pointer_pos());
                    }
                    self.zoom_on_scroll(ui, &resp);
                    if resp.hovered() {
                        if let Some(delta) = ui.input(|i| self.preview_wheel_navigation_delta(i)) {
                            self.navigate(delta);
                        }
                    }
                    let cursor = if self.preview_state.zoom().is_fit() {
                        egui::CursorIcon::ZoomIn
                    } else if dragging {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::Grab
                    };
                    resp.clone().on_hover_cursor(cursor);
                }
                ComparisonShell::Wipe => {
                    resp.clone()
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                }
                ComparisonShell::Split => {}
            }
        }

        // Middle-button drag pans in every mode — including while crop or masking
        // owns the primary pointer — so a zoomed-in mask can be repositioned at
        // 1:1 without leaving the tool, and without painting a stray stroke (the
        // brush/handle interactions act on the *primary* button only). Read
        // straight from pointer input rather than through a `Response` so it can't
        // contend with the tool's own primary-drag interaction over the same rect.
        // This is a fixed navigation gesture, like the click-to-toggle-zoom and
        // primary-drag-pan handled above; it is intentionally not rebindable — the
        // keymap gesture framework models modifier keys, not mouse buttons.
        let middle_pan = ui.input(|i| {
            middle_drag_delta(
                i.pointer.middle_down(),
                i.pointer.latest_pos(),
                area,
                i.pointer.delta(),
            )
        });
        if !popup && middle_pan != egui::Vec2::ZERO {
            self.preview_state.zoom_mut().pan(middle_pan);
        }

        let (img_rect, percent, fitted) = {
            let viewport = if gallery
                && !self.preview_state.zoom().is_fit()
                && compare.shell != ComparisonShell::Split
            {
                ctx.content_rect()
            } else {
                inner
            };
            let rect = self
                .preview_state
                .zoom_mut()
                .image_rect(viewport, full, ppp);
            (
                rect,
                self.preview_state.zoom().percent().unwrap_or(100.0),
                self.preview_state.zoom().is_fit(),
            )
        };

        // Requests use the preceding paint's layout. Give a final gesture or
        // resize a chance to request its new native area even when input stops.
        if last_window != self.preview_state.zoom().visible_window() {
            ctx.request_repaint();
        }
        if gallery {
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("gallery current photo"), img_rect));
            if let Some(frame) = framing::paint(self, ui, inner, img_rect, after_tex) {
                if frame.is_positive() {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new("gallery current photo"), frame));
                    self.crop_interact_and_paint(ui, ctx, frame, area);
                }
                return;
            }
        }
        if gallery && (compare.shell != ComparisonShell::Split || before_tex.is_none()) {
            framing::shadow(ui, img_rect);
        }
        let mut image = egui::Image::new(SizedTexture::new(after_tex.id(), img_rect.size()));
        // A straighten angle previews live: the full-frame image is drawn
        // rotated on screen about the crop center — the same pivot and
        // clockwise-positive convention as the engine — so the axis-aligned
        // crop rect frames exactly what the final render will contain.
        if let Some(c) = self.crop_edit().map(|e| e.crop) {
            if c.angle != 0.0 {
                image = image.rotate(
                    c.angle.to_radians(),
                    egui::vec2(c.x + c.width / 2.0, c.y + c.height / 2.0),
                );
            }
        }
        // Where the "after" image is currently visible on screen, for the clip
        // overlay below (which is always classified from the after RGBA, so it
        // must only ever be painted where the after image itself is showing —
        // never over a Before pane, and at Split's own right-hand rect, not
        // the undivided `img_rect`). An extra clip rect narrows Wipe's after
        // region to the same slice the after image itself is clipped to.
        let mut native_mask = None;
        let mut after_overlay_rect: Option<egui::Rect> = None;
        let mut after_overlay_clip: Option<egui::Rect> = None;
        // A zoomed (or rotated) image pokes past its area; clip so it can't
        // paint over the readout strip or neighboring panels.
        ui.scope(|ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            match (compare.shell, before_tex.as_ref()) {
                (_, None) => {
                    image.paint_at(ui, img_rect);
                    if !fitted {
                        native_mask = native::paint(
                            ui,
                            self.preview_state.preview(),
                            after_tex.id(),
                            img_rect,
                        );
                    }
                    after_overlay_rect = Some(img_rect);
                }
                (ComparisonShell::Single, _) if compare.display() == DisplayImage::After => {
                    image.paint_at(ui, img_rect);
                    after_overlay_rect = Some(img_rect);
                }
                (ComparisonShell::Single, Some(before)) => {
                    egui::Image::new(SizedTexture::new(before.id(), img_rect.size()))
                        .paint_at(ui, img_rect);
                    comparison_badge(ui, img_rect.left_top(), "Before");
                    // Before is shown, not After — no overlay this frame.
                }
                (ComparisonShell::Wipe, Some(before)) => {
                    image.paint_at(ui, img_rect);
                    let split_x = img_rect.left() + img_rect.width() * compare.wipe;
                    let before_clip = egui::Rect::from_min_max(
                        img_rect.min,
                        egui::pos2(split_x, img_rect.bottom()),
                    );
                    ui.scope(|ui| {
                        ui.set_clip_rect(before_clip.intersect(area).intersect(ui.clip_rect()));
                        egui::Image::new(SizedTexture::new(before.id(), img_rect.size()))
                            .paint_at(ui, img_rect);
                    });
                    ui.painter().line_segment(
                        [
                            egui::pos2(split_x, img_rect.top()),
                            egui::pos2(split_x, img_rect.bottom()),
                        ],
                        egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
                    );
                    let handle = egui::pos2(split_x, img_rect.center().y);
                    ui.painter()
                        .circle_filled(handle, 8.0, egui::Color32::from_black_alpha(170));
                    ui.painter().circle_stroke(
                        handle,
                        8.0,
                        egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
                    );
                    comparison_badge(ui, img_rect.left_top(), "Before");
                    comparison_badge(ui, img_rect.right_top() - egui::vec2(74., 0.), "After");
                    // The after image only shows right of `split_x` here;
                    // narrow the overlay to the same slice so it doesn't
                    // bleed onto the before pane at the left.
                    after_overlay_rect = Some(img_rect);
                    after_overlay_clip = Some(egui::Rect::from_min_max(
                        egui::pos2(split_x, img_rect.top()),
                        img_rect.max,
                    ));
                }
                (ComparisonShell::Split, Some(before)) => {
                    let gap = 12.0;
                    let half = (area.width() - gap).max(0.0) / 2.0;
                    let left_area =
                        egui::Rect::from_min_size(area.min, egui::vec2(half, area.height()));
                    let right_area = egui::Rect::from_min_size(
                        egui::pos2(left_area.right() + gap, area.top()),
                        egui::vec2(half, area.height()),
                    );
                    let left_rect = zoom::fit_rect(left_area, full);
                    let right_rect = zoom::fit_rect(right_area, full);
                    if gallery {
                        crate::v2_glass::frost::split(ctx, left_rect, right_rect);
                        framing::shadow(ui, left_rect);
                        framing::shadow(ui, right_rect);
                    }
                    egui::Image::new(SizedTexture::new(before.id(), left_rect.size()))
                        .paint_at(ui, left_rect);
                    egui::Image::new(SizedTexture::new(after_tex.id(), right_rect.size()))
                        .paint_at(ui, right_rect);
                    comparison_badge(ui, left_rect.left_top(), "Before");
                    comparison_badge(ui, right_rect.left_top(), "After");
                    // The after image lives at `right_rect` here, not the
                    // undivided `img_rect` — paint the overlay there instead.
                    after_overlay_rect = Some(right_rect);
                }
            }
        });
        // Highlight/shadow clipping overlay, painted on top of wherever the
        // "after" image (the buffer it was classified from) is actually
        // visible this frame — never over a Before pane. Never during crop
        // mode (the raw frame is shown there for dragging the rect, and
        // clipping isn't the point of that mode); like the mask coverage
        // overlay, clipped to the preview area.
        if !cropping {
            if let (Some(overlay_rect), Some((id, version, path))) =
                (after_overlay_rect, clip_source)
            {
                // The flash setting is read out first, from a field disjoint
                // from `preview_state`: `clip_split` holds the preview buffer
                // and the overlay cache borrowed for the rest of this block,
                // so `self` is not available whole in there.
                let flashing = self.settings_flow.settings.clip_overlay_flash;
                let (source, clip) = self.preview_state.clip_split(id, version, path);
                if let (Some((w, h, rgba)), true) = (source, clip.any_visible()) {
                    ui.scope(|ui| {
                        let mut clip_rect = area.intersect(ui.clip_rect());
                        if let Some(extra) = after_overlay_clip {
                            clip_rect = clip_rect.intersect(extra);
                        }
                        ui.set_clip_rect(clip_rect);
                        clip.draw(ui, ctx, overlay_rect, w, h, rgba, clip_generation, flashing);
                    });
                }
            }
        }
        if !cropping && compare.shell == ComparisonShell::Wipe && resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.preview_state.before_after_mut().wipe =
                    ((pos.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0);
            }
        }
        if cropping {
            self.crop_interact_and_paint(ui, ctx, img_rect, area);
        } else if masking && !mask_before {
            let opacity = ui.opacity();
            if gallery {
                let alpha = crate::v2_develop::guide_opacity(self, ui, img_rect);
                ui.multiply_opacity(alpha);
                if alpha > 0. {
                    crate::v2_develop::extend_guides(self, ui, img_rect, area);
                }
            }
            self.mask_interact_and_paint(ui, ctx, img_rect, area, native_mask);
            ui.set_opacity(opacity);
        }

        if gallery {
            return;
        }
        ui.vertical_centered(|ui| {
            let label = if fitted {
                format!("Fit · {percent:.0}%")
            } else {
                format!("{percent:.0}%")
            };
            // egui's zoom modifier is `Modifiers::COMMAND`, which is ⌘ on macOS
            // and Ctrl elsewhere — name the right key per platform so the hint
            // doesn't send Mac users to a key that never zooms.
            let zoom_key = if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl"
            };
            ui.label(egui::RichText::new(label).weak()).on_hover_text(format!(
                "Wheel changes photo | {zoom_key}+wheel zooms | click toggles fit/zoom | drag pans | middle-drag pans (works while masking)",
            ));
        });
    }

    /// Thumbnail cell height (px) derived from the live filmstrip panel
    /// height (#323), leaving [`FILMSTRIP_METADATA_ROW_HEIGHT`] below it for
    /// the rating/flag row. `filmstrip_height` is always clamped to
    /// [`FILMSTRIP_MIN_HEIGHT`, `FILMSTRIP_MAX_HEIGHT`], so this stays
    /// positive and legible across the whole resizable range.
    pub(crate) fn filmstrip_thumb_height(&self) -> f32 {
        (self.preview_state.filmstrip().height() - FILMSTRIP_METADATA_ROW_HEIGHT).max(1.0)
    }
}

#[cfg(test)]
#[path = "ui_preview_qa.rs"]
mod qa;
