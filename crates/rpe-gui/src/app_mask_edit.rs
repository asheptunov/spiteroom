//! `impl RpeApp` methods for mask component editing: brush strokes, subject select and orientation.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Remove the active component (a mask keeps at least one; delete the mask
    /// itself to drop the last).
    pub(crate) fn delete_active_component(&mut self) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        if self.develop.working().masks[mi].components.len() <= 1 {
            return;
        }
        self.develop.working_mut().masks[mi].components.remove(ci);
        if let Some(edit) = self.mask_edit_mut() {
            edit.active_component = ci.saturating_sub(1);
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Remove the active mask and re-point the selection. Undoable.
    pub(crate) fn delete_active_mask(&mut self) {
        let Some(idx) = self.mask_edit().and_then(|e| e.active) else {
            return;
        };
        if idx >= self.develop.working().masks.len() {
            return;
        }
        self.develop.working_mut().masks.remove(idx);
        self.stage_working(DevelopAction::Mask);
        self.develop.resync_masks(&mut self.canvas);
        if let Some(edit) = self.mask_edit_mut() {
            if edit.active.is_none() {
                edit.allow_lazy_brush = false;
            }
        }
    }

    /// Begin a brush stroke at `screen`, creating the active mask first if the
    /// session doesn't have one. The whole press→drag→release is one undo step
    /// because `record_history` only commits once the pointer is up.
    pub(crate) fn brush_begin(&mut self, img_rect: egui::Rect, screen: egui::Pos2) {
        let Some(edit) = self.mask_edit() else {
            return;
        };
        let params = edit.brush;
        // Resolve (or lazily create) the mask to paint into. A freshly
        // created mask is anchored to the current crop (#270) — as is every
        // authoring site — so painting into it is the identity mapping below.
        let mi = match edit.active {
            Some(i) if i < self.develop.working().masks.len() => i,
            _ if edit.allow_lazy_brush => {
                let anchor = self.develop.working().crop.unwrap_or_default();
                let mut mask = Mask::from_geometry(empty_brush_geometry());
                mask.components[0].anchor = Some(anchor);
                self.develop.working_mut().masks.push(mask);
                let i = self.develop.working().masks.len() - 1;
                if let Some(edit) = self.mask_edit_mut() {
                    edit.active = Some(i);
                    edit.active_component = 0;
                }
                i
            }
            _ => return,
        };
        let ci = self
            .mask_edit()
            .as_ref()
            .map_or(0, |e| e.active_component)
            .min(
                self.develop.working().masks[mi]
                    .components
                    .len()
                    .saturating_sub(1),
            );
        // Map the click through the target component's anchor (#270): a
        // no-op for the common just-created/never-re-cropped case, but keeps
        // the stroke on the pixels under the cursor when painting more onto a
        // component anchored under an older crop. `size` converts the same
        // way so the on-screen brush radius the user set is preserved.
        let full = img_rect.size();
        let uv = self.to_anchor_uv(img_uv(img_rect, screen), full);
        let size = self.remap_size_to_anchor(params.size, full);
        // Only brush components take strokes; on a gradient component the tool is
        // a no-op (the preview drives handles there instead).
        if let Some(MaskGeometry::Brush { strokes }) = self.develop.working_mut().masks[mi]
            .components
            .get_mut(ci)
            .map(|c| &mut c.geometry)
        {
            strokes.push(BrushStroke {
                points: vec![StrokePoint {
                    pos: uv,
                    pressure: 1.0,
                }],
                size,
                feather: params.feather,
                flow: params.flow,
                density: params.density,
                erase: params.erase,
                auto_mask: params.auto_mask,
            });
        }
        if let Some(edit) = self.mask_edit_mut() {
            edit.painting = true;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Extend the in-progress stroke with another sample, skipping points that
    /// barely moved so a held-still pointer doesn't bloat the polyline.
    /// `pressure` is a constant 1.0 — egui surfaces stylus force only on touch
    /// events, not the mouse/pen pointer path, so P2 records uniform pressure.
    pub(crate) fn brush_extend(&mut self, img_rect: egui::Rect, screen: egui::Pos2) {
        let Some((mi, ci)) = self.active_mask_component() else {
            return;
        };
        // Map through the active component's anchor (#270), same as
        // `brush_begin` — a no-op unless it outlived a crop change.
        let uv = self.to_anchor_uv(img_uv(img_rect, screen), img_rect.size());
        let mut appended = false;
        // Only brush components take strokes (see `brush_begin`).
        if let Some(MaskGeometry::Brush { strokes }) = self.develop.working_mut().masks[mi]
            .components
            .get_mut(ci)
            .map(|c| &mut c.geometry)
        {
            if let Some(stroke) = strokes.last_mut() {
                let far_enough = stroke.points.last().is_none_or(|p| {
                    let (dx, dy) = (p.pos[0] - uv[0], p.pos[1] - uv[1]);
                    dx * dx + dy * dy > MIN_STROKE_STEP * MIN_STROKE_STEP
                });
                if far_enough {
                    stroke.points.push(StrokePoint {
                        pos: uv,
                        pressure: 1.0,
                    });
                    appended = true;
                }
            }
        }
        if appended {
            self.stage_working(DevelopAction::Mask);
        }
    }

    /// While crop mode is open, mirror the in-progress rect into `working` (a
    /// full-frame rect collapses to `None`, staying a render passthrough) so
    /// every settled gesture lands on the undo stack like any slider edit —
    /// undo/redo works live inside crop mode, Lightroom-style. Called once
    /// per develop frame, after the overlay has processed input.
    pub(crate) fn write_through_crop(&mut self) {
        let Some(edit) = &self.crop_edit() else {
            return;
        };
        let target = settings_crop(edit.crop);
        if self.develop.working().crop != target {
            self.develop.working_mut().crop = target;
            self.stage_working(DevelopAction::Crop);
        }
    }

    /// Stage a live preview state without touching SQLite. Explicit action
    /// classification is retained until the next successful settle.
    pub(crate) fn stage_working(&mut self, action: DevelopAction) {
        if let Some(edit) = self.mask_edit_mut() {
            edit.review.invalidate();
        }
        if action != DevelopAction::Auto {
            self.develop.history.pending_action = action;
        }
        if let Some(id) = self.develop.working_id {
            let working = self.develop.working().clone();
            if let Some(asset) = self.asset_mut(id) {
                asset.develop = working;
            }
        }
    }

    /// Apply a 90°-rotate or mirror `delta` to the orientation override,
    /// remapping the crop (and any open crop-mode session) with it so both
    /// keep selecting the same image content. One call = one undo step.
    pub(crate) fn apply_orientation_delta(&mut self, delta: Orientation) {
        let current = self.develop.working().orientation.unwrap_or_default();
        let next = current.then(delta);
        self.develop.working_mut().orientation = (next != Orientation::Normal).then_some(next);
        self.develop.working_mut().crop = self
            .develop
            .working_mut()
            .crop
            .map(|c| remap_crop(c, delta));

        if let Some(edit) = self.crop_edit_mut() {
            edit.crop = remap_crop(edit.crop, delta);
            edit.entered = edit.entered.map(|c| remap_crop(c, delta));
            edit.active = None;
            if delta.swaps_dimensions() {
                if let crop::AspectRatio::Ratio(w, h) = edit.ratio {
                    edit.ratio = crop::AspectRatio::Ratio(h, w);
                }
            }
        }

        let action = match delta {
            Orientation::Rotate270 => DevelopAction::RotateLeft,
            Orientation::Rotate90 => DevelopAction::RotateRight,
            Orientation::MirrorHorizontal | Orientation::MirrorVertical => DevelopAction::Mirror,
            _ => DevelopAction::Auto,
        };
        self.stage_working(action);
        self.commit_edit();
    }
}
