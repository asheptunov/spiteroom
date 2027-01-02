//! `impl RpeApp` methods for mask pointer interaction: brush, gradient and handle drags.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
#[path = "ui_mask_gestures.rs"]
mod gestures;
#[path = "ui_mask_placement.rs"]
mod placement;

pub(crate) fn cancel_placement(app: &mut RpeApp, ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Escape))
        && !egui::Popup::is_any_open(ctx)
        && !ctx.any_popup_open()
        && app
            .mask_edit_mut()
            .is_some_and(|edit| edit.placement.take().is_some())
}

impl RpeApp {
    /// Enter crop mode, seeding the editable rect from the active crop (or the
    /// full frame if there is none). No-op if already cropping.
    /// Masking mode's pointer + overlay pass over the fitted/zoomed preview,
    /// analogous to [`Self::crop_interact_and_paint`]. A primary drag paints
    /// the active mask; the coverage overlay and a brush-size cursor ring are
    /// drawn on top. Called from [`Self::preview_image`] once the image rect is
    /// known, so painting maps screen → normalized frame under any zoom/pan.
    pub(crate) fn mask_interact_and_paint(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        area: egui::Rect,
        native_mask: Option<crate::develop_preview::native::CoveragePatch>,
    ) {
        if placement::interact(self, ui, img_rect, area) {
            return;
        }
        if !self
            .mask_edit()
            .is_some_and(MaskEdit::accepts_preview_input)
        {
            return;
        }
        let id = ui.id().with("mask_paint");
        let resp = ui.interact(area, id, egui::Sense::click_and_drag());

        // The active component's geometry decides the interaction: brushes
        // paint, gradients drag handles.
        let gradient = self
            .active_mask_component()
            .and_then(|(mi, ci)| self.develop.working().masks[mi].components.get(ci))
            .is_some_and(|c| !matches!(c.geometry, MaskGeometry::Brush { .. }));

        let target = if gradient {
            self.gradient_interact(ui, &resp, img_rect, area)
        } else {
            self.brush_interact(ui, &resp, img_rect);
            None
        };

        // Coverage overlay (red tint), clipped to the preview area so a zoomed
        // image can't paint it over neighboring panels.
        ui.scope(|ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            self.draw_coverage_overlay(ui, ctx, img_rect, native_mask);
        });

        if gradient {
            self.draw_gradient_handles(ui, img_rect, area, target);
        } else {
            self.draw_brush_cursor(ui, &resp, img_rect, area);
        }
    }

    /// Brush painting over the preview: a primary press/drag paints the active
    /// mask; releasing ends the stroke (its undo step is committed by
    /// `record_history` once no pointer is down).
    fn brush_interact(&mut self, ui: &egui::Ui, resp: &egui::Response, img_rect: egui::Rect) {
        let primary_down =
            resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if primary_down {
            if let Some(pos) = resp.interact_pointer_pos() {
                let painting = self.mask_edit().is_some_and(|e| e.painting);
                if painting {
                    self.brush_extend(img_rect, pos);
                } else {
                    self.brush_begin(img_rect, pos);
                }
            }
        } else if let Some(edit) = self.mask_edit_mut() {
            edit.painting = false;
        }
    }

    /// The brush-size cursor ring at the pointer (radius = size × the frame's
    /// long edge, in screen points).
    fn draw_brush_cursor(
        &self,
        ui: &egui::Ui,
        resp: &egui::Response,
        img_rect: egui::Rect,
        area: egui::Rect,
    ) {
        let preview = ui.ctx().data_mut(|d| {
            d.remove_temp::<bool>(egui::Id::new("brush-preview"))
                .unwrap_or(false)
        });
        let center = preview.then(|| area.intersect(img_rect).center());
        if let Some(pos) = center
            .or_else(|| resp.hover_pos())
            .or_else(|| resp.interact_pointer_pos())
        {
            if area.contains(pos) {
                if let Some(edit) = self.mask_edit() {
                    let long_edge = img_rect.width().max(img_rect.height());
                    let r = (edit.brush.size * long_edge).max(1.0);
                    let color = if edit.brush.erase {
                        egui::Color32::from_rgb(120, 180, 255)
                    } else {
                        egui::Color32::WHITE
                    };
                    // The brush is a cursor. Its ring can cross the matte while
                    // the stroke itself remains confined to the image.
                    let painter = if crate::v2::enabled(ui.ctx()) {
                        ui.painter().clone()
                    } else {
                        ui.painter_at(area)
                    };
                    let core = r * (1. - edit.brush.feather.clamp(0., 1.));
                    if r - core > 1.5 && core > 0.5 {
                        painter.circle_stroke(
                            pos,
                            core,
                            (2., egui::Color32::from_black_alpha(135)),
                        );
                        painter.circle_stroke(pos, core, (1., color.gamma_multiply(0.85)));
                    }
                    painter.circle_stroke(pos, r, egui::Stroke::new(1.5_f32, color));
                    painter.circle_stroke(
                        pos,
                        r,
                        egui::Stroke::new(0.5_f32, egui::Color32::from_black_alpha(160)),
                    );
                }
            }
            if !preview {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
    }

    /// Gradient handle manipulation: a primary press near a handle grabs it, a
    /// drag moves it (translating a radial from its center, resizing from an
    /// edge). Failing that, a press inside a radial's ellipse body grabs the
    /// whole mask to move it (Lightroom's "click anywhere inside to move").
    /// One settled drag is one undo step, like a brush stroke.
    fn gradient_interact(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        img_rect: egui::Rect,
        area: egui::Rect,
    ) -> Option<MaskHandle> {
        if !resp.is_pointer_button_down_on() || !ui.input(|i| i.pointer.primary_down()) {
            if let Some(edit) = self.mask_edit_mut() {
                edit.handle_drag = None;
                edit.body_drag = None;
                edit.review.rotation = None;
                edit.review.linear_grab_offset = None;
                edit.review.radial_rotation = None;
            }
        }
        let (mi, ci) = self.active_mask_component()?;
        let gallery_linear = crate::v2::enabled(ui.ctx())
            && matches!(
                self.develop.working().masks[mi].components[ci].geometry,
                MaskGeometry::Linear { .. }
            );
        let target = gestures::gesture(self, ui, resp, img_rect);
        if gallery_linear || target.is_some() {
            return target;
        }
        let full = img_rect.size();
        let to_screen = |uv: [f32; 2]| {
            img_rect.min + egui::vec2(uv[0] * img_rect.width(), uv[1] * img_rect.height())
        };
        let primary_down =
            resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if primary_down {
            if let Some(pos) = resp.interact_pointer_pos() {
                // Keep dragging the grabbed handle; otherwise grab the nearest
                // one within reach on this press. `mask_handles` returns
                // anchor-space uv (#270), so hit-testing against the screen
                // position goes through `to_display_uv` first.
                let held = self.mask_edit().and_then(|e| e.handle_drag);
                let handle = held.or_else(|| {
                    const GRAB: f32 = 12.0;
                    let handles =
                        mask_handles(&self.develop.working().masks[mi].components[ci].geometry);
                    handles
                        .into_iter()
                        .map(|(h, uv)| {
                            (h, (to_screen(self.to_display_uv(uv, full)) - pos).length())
                        })
                        .filter(|(_, d)| *d <= GRAB)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(h, _)| h)
                });
                if let Some(h) = handle {
                    if let Some(e) = self.mask_edit_mut() {
                        e.handle_drag = Some(h);
                        e.body_drag = None;
                    }
                    let uv = self.to_anchor_uv(img_uv(img_rect, pos), full);
                    self.drag_mask_handle(h, uv);
                } else {
                    // No named handle in reach: keep dragging a body grab
                    // already in progress, otherwise start one if the press
                    // landed inside the ellipse. Mapped through the anchor
                    // (#270) so both the hit-test and the drag delta operate
                    // in the same space as the stored geometry.
                    let uv = self.to_anchor_uv(img_uv(img_rect, pos), full);
                    let held_body = self.mask_edit().and_then(|e| e.body_drag);
                    let body = held_body.or_else(|| {
                        radial_body_origin(
                            &self.develop.working().masks[mi].components[ci].geometry,
                            uv,
                        )
                        .map(|origin| BodyDrag {
                            anchor_uv: uv,
                            origin,
                        })
                    });
                    if let Some(bd) = body {
                        if let Some(e) = self.mask_edit_mut() {
                            e.body_drag = Some(bd);
                        }
                        self.drag_mask_body(bd, uv);
                    }
                }
            }
        } else if let Some(edit) = self.mask_edit_mut() {
            edit.handle_drag = None;
            edit.body_drag = None;
        }
        if resp.hover_pos().is_some_and(|p| area.contains(p)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        None
    }

    /// Move `handle` of the active mask component to normalized `uv` (loosely
    /// clamped so it can sit just off-frame), then persist for the live render.
    pub(crate) fn drag_mask_handle(&mut self, handle: MaskHandle, uv: [f32; 2]) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let c = |x: f32| x.clamp(-0.5, 1.5);
        {
            let geometry = &mut self.develop.working_mut().masks[mi].components[ci].geometry;
            match (geometry, handle) {
                (MaskGeometry::Linear { start, .. }, MaskHandle::LinearStart) => {
                    *start = [c(uv[0]), c(uv[1])];
                }
                (MaskGeometry::Linear { end, .. }, MaskHandle::LinearEnd) => {
                    *end = [c(uv[0]), c(uv[1])];
                }
                (MaskGeometry::Linear { start, end }, MaskHandle::LinearMove) => {
                    // Translate both endpoints by the same delta so the
                    // gradient's direction and length are unchanged.
                    let mid = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
                    let delta = [uv[0] - mid[0], uv[1] - mid[1]];
                    *start = [c(start[0] + delta[0]), c(start[1] + delta[1])];
                    *end = [c(end[0] + delta[0]), c(end[1] + delta[1])];
                }
                (MaskGeometry::Radial { center, .. }, MaskHandle::RadialCenter) => {
                    *center = [c(uv[0]), c(uv[1])];
                }
                (
                    MaskGeometry::Radial {
                        center,
                        radius,
                        angle,
                        feather,
                    },
                    MaskHandle::RadialFeather,
                ) => {
                    *feather = radial_feather_at(uv, *center, *radius, *angle);
                }
                (
                    MaskGeometry::Radial {
                        center,
                        radius,
                        angle,
                        ..
                    },
                    MaskHandle::RadialEdgeX,
                ) => {
                    // Project the drag onto the rotated x-axis so resizing works
                    // at any tilt (axis unit dir is R(angle)·[1,0]).
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let dx = uv[0] - center[0];
                    let dy = uv[1] - center[1];
                    radius[0] = (dx * cos + dy * sin).abs().max(0.01);
                }
                (
                    MaskGeometry::Radial {
                        center,
                        radius,
                        angle,
                        ..
                    },
                    MaskHandle::RadialEdgeY,
                ) => {
                    // Rotated y-axis unit dir is R(angle)·[0,1] = [-sin, cos].
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let dx = uv[0] - center[0];
                    let dy = uv[1] - center[1];
                    radius[1] = (-dx * sin + dy * cos).abs().max(0.01);
                }
                (MaskGeometry::Rect { min, .. }, MaskHandle::RectMin) => {
                    *min = [c(uv[0]), c(uv[1])];
                }
                (MaskGeometry::Rect { max, .. }, MaskHandle::RectMax) => {
                    *max = [c(uv[0]), c(uv[1])];
                }
                _ => {}
            }
        }
        self.finish_mask_geometry_edit();
    }

    /// Translate the active radial's `center` by the drag from `drag.anchor_uv`
    /// to `uv`, applied on top of `drag.origin` (the center at grab time) —
    /// the exact-delta counterpart of [`Self::drag_mask_handle`] used for
    /// dragging a radial's body instead of a named handle.
    fn drag_mask_body(&mut self, drag: BodyDrag, uv: [f32; 2]) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let c = |x: f32| x.clamp(-0.5, 1.5);
        if let MaskGeometry::Radial { center, .. } =
            &mut self.develop.working_mut().masks[mi].components[ci].geometry
        {
            let delta = [uv[0] - drag.anchor_uv[0], uv[1] - drag.anchor_uv[1]];
            *center = [c(drag.origin[0] + delta[0]), c(drag.origin[1] + delta[1])];
        }
        self.finish_mask_geometry_edit();
    }

    /// Invalidate the active mask's overlay cache and stage the edit for the
    /// live render/undo — the common tail of every gradient geometry drag.
    fn finish_mask_geometry_edit(&mut self) {
        if let Some(edit) = self.mask_edit_mut() {
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }
}

#[cfg(test)]
#[path = "ui_mask_interact_tests.rs"]
mod tests;
