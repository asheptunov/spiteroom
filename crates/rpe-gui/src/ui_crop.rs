//! `impl RpeApp` methods for gradient/coverage overlays and crop-mode entry/controls.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Draw the active gradient's guide lines/ellipse and its handles.
    pub(crate) fn draw_gradient_handles(
        &self,
        ui: &egui::Ui,
        img_rect: egui::Rect,
        area: egui::Rect,
        target: Option<MaskHandle>,
    ) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        let geometry = &self.develop.working().masks[mi].components[ci].geometry;
        let painter = ui.painter_at(area);
        let full = img_rect.size();
        // The geometry's own coordinates are anchor-space (#270); map through
        // the anchor before converting to screen, so a component that
        // outlived a crop change still draws at its correct content position.
        let to_screen = |uv: [f32; 2]| {
            let uv = self.to_display_uv(uv, full);
            img_rect.min + egui::vec2(uv[0] * img_rect.width(), uv[1] * img_rect.height())
        };
        let line = egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(200));
        let mut radial_tip = None;
        match geometry {
            // No handles: brushes are painted, rasters are baked.
            MaskGeometry::Brush { .. } | MaskGeometry::Raster { .. } => return,
            MaskGeometry::Linear { start, end } => {
                let (a, b) = (to_screen(*start), to_screen(*end));
                // The gradient axis, plus a perpendicular tick at each endpoint.
                painter.line_segment([a, b], line);
                let dir = (b - a).normalized();
                let perp = egui::vec2(-dir.y, dir.x) * 24.0;
                painter.line_segment([a - perp, a + perp], line);
                painter.line_segment([b - perp, b + perp], line);
            }
            MaskGeometry::Radial {
                center,
                radius,
                angle,
                feather,
            } => {
                // Approximate the (rotated) ellipse with a polyline in screen
                // space: each boundary point is the ellipse-frame point rotated
                // forward by `angle`, matching the coverage exactly.
                let ellipse_point = |scale: f32, t: f32| {
                    let r = rotate_uv(
                        [radius[0] * scale * t.cos(), radius[1] * scale * t.sin()],
                        *angle,
                    );
                    to_screen([center[0] + r[0], center[1] + r[1]])
                };
                let c = to_screen(*center);
                let mut prev = None;
                for k in 0..=48 {
                    let t = k as f32 / 48.0 * std::f32::consts::TAU;
                    let p = ellipse_point(1.0, t);
                    if let Some(pp) = prev {
                        painter.line_segment([pp, p], line);
                    }
                    prev = Some(p);
                }
                // The feather boundary — where the falloff begins, at
                // `1 - feather` of the way to the edge — as a dashed ring
                // (Lightroom's draggable inner feather ellipse). Hidden once
                // it coincides with the outer edge (feather ~ 0).
                let inner = 1.0 - feather.clamp(0.0, 1.0);
                if inner < 0.995 {
                    let dash = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(255, 190, 60));
                    for k in (0..48).step_by(2) {
                        let t0 = k as f32 / 48.0 * std::f32::consts::TAU;
                        let t1 = (k + 1) as f32 / 48.0 * std::f32::consts::TAU;
                        painter.line_segment(
                            [ellipse_point(inner, t0), ellipse_point(inner, t1)],
                            dash,
                        );
                    }
                }
                // A stem from the center to the rotation handle so the tilt reads
                // at a glance.
                let stem = rotate_uv([0.0, -(radius[1] + RADIAL_ROTATE_GAP)], *angle);
                // Drawing and hit-testing share the last transported guide.
                let guide = self
                    .mask_edit()
                    .and_then(|edit| edit.review.radial_tip((mi, ci), geometry));
                let tip = to_screen(guide.unwrap_or([center[0] + stem[0], center[1] + stem[1]]));
                painter.line_segment([c, tip], line);
                radial_tip = Some(tip);
            }
            MaskGeometry::Rect { min, max, .. } => {
                // Outline the axis-aligned box through its four corners.
                let tl = to_screen([min[0], min[1]]);
                let br = to_screen([max[0], max[1]]);
                painter.rect_stroke(
                    egui::Rect::from_two_pos(tl, br),
                    0.0,
                    line,
                    egui::StrokeKind::Middle,
                );
            }
        }
        for (handle, uv) in mask_handles(geometry) {
            let p = if handle == MaskHandle::RadialRotate {
                radial_tip.unwrap_or_else(|| to_screen(uv))
            } else {
                to_screen(uv)
            };
            // Move handles (translate the whole mask) get a distinct accent
            // color, and the feather handle matches its dashed ring, so the
            // handle set doesn't read as one undifferentiated blob of dots.
            let fill = match handle {
                MaskHandle::LinearMove | MaskHandle::RadialCenter => {
                    egui::Color32::from_rgb(80, 160, 255)
                }
                MaskHandle::RadialFeather => egui::Color32::from_rgb(255, 190, 60),
                _ => egui::Color32::from_black_alpha(160),
            };
            let highlighted = if matches!(geometry, MaskGeometry::Linear { .. }) {
                target == Some(handle)
            } else {
                ui.rect_contains_pointer(egui::Rect::from_center_size(p, egui::Vec2::splat(24.)))
            };
            if crate::v2::enabled(ui.ctx()) && highlighted {
                painter.circle_filled(p, 10., egui::Color32::from_white_alpha(54));
                painter.circle_stroke(
                    p,
                    10.,
                    egui::Stroke::new(1., egui::Color32::from_white_alpha(210)),
                );
            }
            painter.circle_filled(p, 5.0, fill);
            painter.circle_stroke(p, 5.0, egui::Stroke::new(2.0_f32, egui::Color32::WHITE));
        }
    }

    /// Build (or reuse) and paint the active mask's exact render-derived
    /// coverage over `img_rect`. Coverage already includes mask opacity and all
    /// pixel gates; this layer only applies the red visualization tint.
    pub(crate) fn draw_coverage_overlay(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        native_mask: Option<crate::develop_preview::native::CoveragePatch>,
    ) {
        let gallery = crate::v2::enabled(ctx);
        if gallery && crate::v2_develop::slider_active(ctx) {
            return;
        }
        let Some(idx) = self
            .mask_edit()
            .and_then(crate::ui_masking_list::display_index)
        else {
            return;
        };
        if idx >= self.develop.working().masks.len() {
            return;
        }
        let Some(id) = self.session.active_id() else {
            return;
        };
        let Some(path) = self.asset(id).map(|asset| asset.path.clone()) else {
            return;
        };
        // Keyed on `working_version` too (see the `develop_view` render call
        // for the full rationale) so a mask coverage overlay from a different
        // Develop version of this same photo never bleeds through (#276).
        let version = self.develop.working_version.unwrap_or(-1);
        if gallery
            && self
                .mask_edit()
                .is_some_and(|e| e.painting || e.body_drag.is_some() || e.handle_drag.is_some())
        {
            crate::ui_masking_list::paint_proxy(self, ui, idx, img_rect);
            return;
        }
        let generation = self.preview_state.preview().shown_generation();
        let Some(coverage) = self
            .preview_state
            .preview()
            .mask_coverage_for(id, version, &path, idx)
        else {
            if gallery {
                crate::ui_masking_list::paint_proxy(self, ui, idx, img_rect);
            }
            return;
        };
        let (w, h) = (coverage.width, coverage.height);
        let view = self.develop.working().crop.unwrap_or_default();

        let stale = self
            .mask_edit()
            .as_ref()
            .and_then(|e| e.overlay.as_ref())
            .is_none_or(|overlay| {
                overlay.generation != generation
                    || overlay.mask_index != idx
                    || overlay.dims != (w, h)
                    || overlay.view != view
            });
        if stale {
            let image = mask_overlay_image(coverage);
            let tex = crate::textures::overlay(ctx, "mask_overlay", image);
            let cache = OverlayCache {
                generation,
                mask_index: idx,
                dims: (w, h),
                view,
                tex,
            };
            if let Some(edit) = self.mask_edit_mut() {
                edit.overlay = Some(cache);
            }
        }

        if let Some(o) = self.mask_edit().and_then(|e| e.overlay.as_ref()) {
            let tint = crate::v2::lenses::coverage_tint(ctx);
            let base = egui::Image::new(SizedTexture::new(o.tex.id(), img_rect.size())).tint(tint);
            if let Some(patch) = native_mask.filter(|p| p.index == idx) {
                patch.paint(ui, &base, img_rect, tint);
            } else {
                base.paint_at(ui, img_rect);
            }
        }
    }

    /// Enter crop mode. Crop and masking are mutually exclusive tools, and
    /// that is now structural: assigning `CanvasMode::Crop` replaces whatever
    /// the canvas held, so there is no surviving mask session to clear. The
    /// `self.mask_edit = None;` that used to sit here — going around both
    /// `set_develop_tool_mode` and its assertion — is gone with the field.
    pub(crate) fn enter_crop_mode(&mut self) {
        if matches!(self.canvas, CanvasMode::Crop(_)) {
            return;
        }
        crate::version_compare::close(self);
        self.canvas = CanvasMode::Crop(CropEdit {
            crop: self.develop.working().crop.unwrap_or_default(),
            entered: self.develop.working().crop,
            active: None,
            ratio: crop::AspectRatio::Original,
            locked: false,
            img_aspect: 1.0,
        });
    }

    /// Confirm crop mode: make sure the final rect is in `working` and exit.
    /// Edits write through at the *end* of each develop frame while keys are
    /// handled at the *start*, so this final write is a safeguard for any
    /// same-frame mutation the write-through hasn't seen yet.
    pub(crate) fn confirm_crop(&mut self) {
        let Some(edit) = self.take_crop_edit() else {
            return;
        };
        rpe_core::orientation_edit::set_recipe_crop(
            self.develop.working_mut(),
            settings_crop(edit.crop),
        );
        self.stage_working(DevelopAction::Crop);
        self.commit_edit();
    }

    /// Cancel crop mode, reverting to the crop active when the mode was
    /// entered. Crop-mode edits write through to `working` live, so the
    /// revert is a real edit — itself undoable, like Lightroom.
    pub(crate) fn cancel_crop(&mut self) {
        if let Some(edit) = self.take_crop_edit() {
            rpe_core::orientation_edit::set_recipe_crop(self.develop.working_mut(), edit.entered);
            self.stage_working(DevelopAction::Crop);
            self.commit_edit();
        }
    }

    /// Reset the in-progress crop back to the full frame (crop mode only). The
    /// change only lands in `working` on Apply, like any other crop-mode edit.
    pub(crate) fn reset_crop_edit(&mut self) {
        if let Some(edit) = self.crop_edit_mut() {
            edit.crop = Crop::default();
        }
    }

    /// Lock the crop to `ratio` and snap the current rect to it. Selecting a
    /// preset always engages the lock (Lightroom behavior).
    pub(crate) fn set_crop_ratio(&mut self, ratio: crop::AspectRatio) {
        if let Some(edit) = self.crop_edit_mut() {
            edit.ratio = ratio;
            edit.locked = true;
            edit.snap_to_ratio();
        }
    }

    /// Drop the ratio lock (the picker's "Free" entry), leaving the rect as-is.
    pub(crate) fn unlock_crop(&mut self) {
        if let Some(edit) = self.crop_edit_mut() {
            edit.locked = false;
        }
    }

    /// Toggle the ratio padlock. Engaging it snaps the rect to the active ratio;
    /// releasing it leaves the rect as-is for free-form resizing.
    pub(crate) fn toggle_crop_lock(&mut self) {
        if let Some(edit) = self.crop_edit_mut() {
            edit.locked = !edit.locked;
            if edit.locked {
                edit.snap_to_ratio();
            }
        }
    }

    /// Flip the active ratio to its reciprocal (`X`), `Original` included
    /// (Lightroom flips it too). When locked, the rect's pixel extents swap
    /// about its center (shrunk only if the frame forces it), so flip/unflip
    /// round-trips instead of ratcheting the crop smaller. A no-op for square
    /// ratios, which flip to themselves.
    pub(crate) fn flip_crop_ratio(&mut self) {
        if let Some(edit) = self.crop_edit_mut() {
            if !edit.ratio.is_flippable() {
                return;
            }
            edit.ratio = edit.ratio.flipped();
            if edit.locked {
                edit.crop = crop::flip_fit(edit.crop, edit.img_aspect);
                edit.refit_angle();
            }
        }
    }
}
