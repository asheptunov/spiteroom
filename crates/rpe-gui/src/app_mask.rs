//! `impl RpeApp` methods for mask construction: adding masks, components, anchors and geometry.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

pub(crate) const MIN_BRUSH_SIZE: f32 = 0.005;
pub(crate) const MAX_BRUSH_SIZE: f32 = 0.5;

impl RpeApp {
    /// Seed an empty Brush layer for tests that need an existing mask.
    #[cfg(test)]
    pub(crate) fn add_brush_mask(&mut self) {
        self.add_geometry_mask(empty_brush_geometry());
    }

    /// Append a single-component mask carrying `geometry`, anchored to the
    /// current crop (#270), select it, and persist.
    pub(crate) fn add_geometry_mask(&mut self, geometry: MaskGeometry) {
        let anchor = self.develop.working().crop.unwrap_or_default();
        self.push_anchored_geometry_mask(geometry, anchor);
    }

    /// As [`Self::add_geometry_mask`], but anchored to an explicit crop
    /// rather than the current one (#270) — used to land an async Select
    /// Subject result under the crop captured at spawn time, which may no
    /// longer be the current crop by the time inference finishes.
    fn push_anchored_geometry_mask(&mut self, geometry: MaskGeometry, anchor: Crop) {
        let mut mask = Mask::from_geometry(geometry);
        mask.components[0].anchor = Some(anchor);
        self.push_mask(mask);
    }

    /// Arm a geometric mask for placement on the preview. Brush masks keep
    /// their direct painting behavior.
    pub(crate) fn start_geometry_mask(&mut self, geometry: MaskGeometry) {
        self.enter_mask_mode();
        let Some(edit) = self.mask_edit_mut() else {
            return;
        };
        edit.preview_before = false;
        if matches!(geometry, MaskGeometry::Brush { .. }) {
            edit.active = None;
            edit.active_component = 0;
            edit.placement = None;
            edit.allow_lazy_brush = true;
            edit.overlay = None;
        } else {
            edit.placement = Some(MaskPlacement {
                geometry,
                start: None,
            });
        }
    }

    pub(crate) fn duplicate_mask(&mut self, index: usize) {
        let Some(mask) = self.develop.working().masks.get(index).cloned() else {
            return;
        };
        self.enter_mask_mode();
        if self.mask_edit().is_some() {
            self.push_mask(mask);
        }
    }

    pub(crate) fn duplicate_mask_component(&mut self, index: usize, child: usize) {
        let Some(mut component) = self
            .develop
            .working()
            .masks
            .get(index)
            .and_then(|mask| mask.components.get(child))
            .cloned()
        else {
            return;
        };
        component.op = CombineOp::Add;
        let mask = Mask {
            name: component.name.clone(),
            components: vec![component],
            adjustments: Default::default(),
            invert: false,
            opacity: 1.0,
        };
        self.push_mask(mask);
    }

    fn push_mask(&mut self, mask: Mask) {
        self.develop.working_mut().masks.push(mask);
        let idx = self.develop.working().masks.len() - 1;
        if let Some(edit) = self.mask_edit_mut() {
            edit.placement = None;
            edit.active = Some(idx);
            edit.preview_before = false;
            edit.active_component = 0;
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    pub(crate) fn finish_mask_shortcut(&mut self, ctx: &egui::Context) {
        if self.mask_edit().is_some_and(|edit| {
            edit.review.rename.is_none()
                && !edit.painting
                && edit.handle_drag.is_none()
                && edit.body_drag.is_none()
        }) && !egui::Popup::is_any_open(ctx)
            && !ctx.any_popup_open()
        {
            self.exit_mask_mode();
            crate::v2_glass::dismiss(ctx, crate::v2_glass::Side::Masks);
        }
    }

    pub(crate) fn step_mask_brush(&mut self, ctx: &egui::Context, factor: f32) {
        let brush_component = self.active_mask_component().is_some_and(|(mi, ci)| {
            matches!(
                self.develop.working().masks[mi].components[ci].geometry,
                MaskGeometry::Brush { .. }
            )
        });
        let Some(edit) = self.mask_edit_mut() else {
            return;
        };
        let lazy_brush = edit.active.is_none() && edit.allow_lazy_brush;
        if edit.painting || edit.placement.is_some() || (!brush_component && !lazy_brush) {
            return;
        }
        edit.brush.size = (edit.brush.size * factor).clamp(MIN_BRUSH_SIZE, MAX_BRUSH_SIZE);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("brush-preview"), true));
        ctx.request_repaint();
    }

    /// The active mask + component indices, each clamped to what exists.
    pub(crate) fn active_mask_component(&self) -> Option<(usize, usize)> {
        let edit = self.mask_edit()?;
        let mi = edit.active?;
        let mask = self.develop.working().masks.get(mi)?;
        if mask.components.is_empty() {
            return None;
        }
        Some((mi, edit.active_component.min(mask.components.len() - 1)))
    }

    /// The active mask component's anchor crop, or the current crop when
    /// there is no active component or it isn't anchored (#270) — the same
    /// "`None` means the current crop" fallback [`rpe_core::mask`] applies.
    fn active_anchor(&self) -> Crop {
        self.active_mask_component()
            .and_then(|(mi, ci)| self.develop.working().masks[mi].components.get(ci))
            .and_then(|c| c.anchor)
            .unwrap_or_else(|| self.develop.working().crop.unwrap_or_default())
    }

    /// Display uv → the active component's anchor uv (#270). `full` is the
    /// displayed frame's size (see [`oriented_from_view`]); identity when the
    /// active component's anchor equals the current crop, which is the
    /// overwhelmingly common case (a component just authored, or one never
    /// anchored under an older crop).
    pub(crate) fn to_anchor_uv(&self, uv: [f32; 2], full: egui::Vec2) -> [f32; 2] {
        let view = self.develop.working().crop.unwrap_or_default();
        let anchor = self.active_anchor();
        let (ow, oh) = oriented_from_view(full, view);
        view.remap_uv(&anchor, uv, ow, oh)
    }

    /// The active component's anchor uv → display uv (#270) — the exact
    /// inverse of [`Self::to_anchor_uv`], used to draw a component's own
    /// stored (anchor-space) geometry at its correct on-screen position.
    pub(crate) fn to_display_uv(&self, uv: [f32; 2], full: egui::Vec2) -> [f32; 2] {
        let view = self.develop.working().crop.unwrap_or_default();
        let anchor = self.active_anchor();
        let (ow, oh) = oriented_from_view(full, view);
        anchor.remap_uv(&view, uv, ow, oh)
    }

    /// Convert a brush size (fraction of the *current view's* long edge, what
    /// the size slider means to the user) into the fraction of the active
    /// component's anchor frame that spans the same on-screen pixel extent
    /// (#270) — so a stroke painted onto a component anchored under an older
    /// crop keeps the radius the user actually set.
    pub(crate) fn remap_size_to_anchor(&self, size: f32, full: egui::Vec2) -> f32 {
        let view = self.develop.working().crop.unwrap_or_default();
        let anchor = self.active_anchor();
        let (ow, oh) = oriented_from_view(full, view);
        view.remap_size(&anchor, size, ow, oh)
    }

    /// Add a combine component (`Add` by default) to the active mask,
    /// anchored to the current crop (#270), and select it — Lightroom's "add
    /// to / subtract from" a mask.
    pub(crate) fn add_component(&mut self, geometry: MaskGeometry, op: CombineOp) {
        let anchor = self.develop.working().crop.unwrap_or_default();
        let Some(mi) = self.mask_edit().and_then(|e| e.active) else {
            return;
        };
        let Some(mask) = self.develop.working_mut().masks.get_mut(mi) else {
            return;
        };
        mask.components
            .push(MaskComponent::anchored(geometry, op, anchor));
        let ci = mask.components.len() - 1;
        if let Some(edit) = self.mask_edit_mut() {
            edit.active_component = ci;
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }

    /// Render one compact Lightroom-style component-operation menu. Synchronous
    /// geometry choices return through `ComponentAction` so the caller can
    /// apply them after the panel has finished borrowing its widgets; AI
    /// choices start the existing worker after the popup closes.
    pub(crate) fn component_operation_menu(
        &mut self,
        ui: &mut egui::Ui,
        mask_idx: usize,
        op: CombineOp,
        subject_input: Option<(rpe_catalog::AssetId, std::path::PathBuf)>,
        subject_busy: bool,
        venn: bool,
    ) -> Option<ComponentAction> {
        let (label, hint) = match op {
            CombineOp::Add => ("Add", "Add another mask component to the active mask"),
            CombineOp::Subtract => ("Subtract", "Exclude the new selection from the mask"),
            CombineOp::Intersect => (
                "Intersect with",
                "Keep only the overlap between the active mask and another component",
            ),
        };
        let mut choice = None;
        let choices =
            |ui: &mut egui::Ui| choice = picker::choices(ui, subject_input.is_some(), subject_busy);
        if venn {
            let button = picker::operation_button(ui, op);
            egui::Popup::menu(&button)
                .sense(crate::v2_focus::SURFACE)
                .show(choices);
            button.on_hover_text(hint);
        } else {
            ui.menu_button(label, choices).response.on_hover_text(hint);
        }
        match choice? {
            Choice::Geometry(g) => Some(ComponentAction::Add(g, op)),
            Choice::Ai(ai) => {
                let (asset, path) = subject_input?;
                let kind = subject_select::SubjectTargetKind::AddToMask(mask_idx);
                self.start_subject(ui.ctx(), (asset, path), kind, op, ai);
                None
            }
        }
    }

    /// Launch an AI selection as a new mask (which ignores `op`) or as a combine
    /// component with the given op — the async equivalent of an
    /// `Add`/`Subtract`/`Intersect` tool button. The op rides `SubjectTarget` so it survives the off-thread job and
    /// is applied when the baked raster lands (see `pump_subject_select`). The
    /// current crop is captured now as the raster's anchor (#270) — the same
    /// clone-point as the settings the worker renders with (`self.develop.working()`),
    /// since the raster's grid spans the frame it was segmented from, which
    /// may no longer be the current crop by the time inference finishes.
    pub(crate) fn start_subject(
        &mut self,
        ctx: &egui::Context,
        (asset, path): (rpe_catalog::AssetId, std::path::PathBuf),
        kind: subject_select::SubjectTargetKind,
        op: CombineOp,
        ai: subject_select::AiTarget,
    ) {
        if self.overlays.rename.is_busy() {
            self.subject_error = Some(rename_flow::BUSY.into());
            return;
        }
        self.subject_error = None;
        let anchor = self.develop.working().crop.unwrap_or_default();
        let frame = self.asset(asset).map_or(0, |a| a.frame_index);
        self.subject.start(
            ctx,
            (path, frame),
            self.session.catalog.path(),
            crate::ui_masking_component::frame::seen(self.develop.working(), kind),
            subject_select::SubjectTarget {
                asset,
                kind,
                op,
                ai,
                anchor,
            },
        );
    }

    /// Absorb a finished Select Subject job: attach the baked raster to the
    /// target captured at click time, re-validated against the present — the
    /// photo may have changed and the target mask may be gone by the time
    /// inference lands.
    pub(crate) fn pump_subject_select(&mut self) {
        let Some(outcome) = self.subject.poll() else {
            return;
        };
        match outcome {
            Ok((geometry, target)) => {
                self.subject_error = None;
                if self.session.active_id() != Some(target.asset) {
                    // The user moved on; a subject raster is only meaningful
                    // for the photo it was segmented from.
                    self.status =
                        "Select Subject finished after the photo changed; discarded.".to_string();
                    return;
                }
                // Keep a slider value still pending as its own step.
                self.commit_edit();
                match target.kind {
                    subject_select::SubjectTargetKind::AddToMask(mi)
                        if mi < self.develop.working().masks.len() =>
                    {
                        // Directly by index — the mask may no longer be the
                        // active one, but it's still the one the user asked on.
                        self.develop.working_mut().masks[mi]
                            .components
                            .push(MaskComponent::anchored(geometry, target.op, target.anchor));
                        let ci = self.develop.working().masks[mi].components.len() - 1;
                        if let Some(edit) = self.mask_edit_mut() {
                            if edit.active == Some(mi) {
                                edit.active_component = ci;
                            }
                            edit.overlay = None;
                        }
                        self.stage_working(DevelopAction::Mask);
                    }
                    subject_select::SubjectTargetKind::Replace { mask, component } => {
                        let at = (mask, component);
                        crate::ui_masking_component::frame::replace(self, geometry, &target, at);
                    }
                    // Target mask deleted mid-flight: land the result as a
                    // fresh mask rather than dropping ~a minute of work. Still
                    // anchored to the crop captured at spawn (#270), not
                    // whatever the current crop is now.
                    subject_select::SubjectTargetKind::AddToMask(_)
                    | subject_select::SubjectTargetKind::NewMask => {
                        self.push_anchored_geometry_mask(geometry, target.anchor)
                    }
                }
            }
            Err(e) => self.subject_error = Some(e),
        }
    }
}

pub(crate) fn draw_operation(ui: &egui::Ui, center: egui::Pos2, op: CombineOp) {
    let p = ui.painter();
    let ink = ui.visuals().text_color();
    let left = center - egui::vec2(4., 0.);
    let right = center + egui::vec2(4., 0.);
    for step in -6..=6 {
        let y = step as f32;
        let x = (49. - y * y).sqrt();
        let (a, b) = match op {
            CombineOp::Add => (-4. - x, 4. + x),
            CombineOp::Subtract => (-4. - x, (-4. + x).min(4. - x)),
            CombineOp::Intersect => (4. - x, -4. + x),
        };
        if b > a {
            p.line_segment(
                [center + egui::vec2(a, y), center + egui::vec2(b, y)],
                egui::Stroke::new(1., ink.gamma_multiply(0.68)),
            );
        }
    }
    for c in [left, right] {
        p.circle_stroke(c, 7., egui::Stroke::new(1., ink));
    }
}

#[path = "ui_mask_picker.rs"]
mod picker;
pub(crate) use picker::{choices, invert_button, Choice};
