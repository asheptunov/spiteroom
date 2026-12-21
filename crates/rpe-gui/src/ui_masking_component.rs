//! `impl RpeApp` methods for the active mask component editor and local adjustment sliders.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
use crate::v2::toggle;
#[path = "ui_mask_tools.rs"]
mod tools;

impl RpeApp {
    /// The active mask's editor: delete/invert/opacity, the component list and
    /// operation menus, the active component, and its local adjustments.
    #[allow(clippy::type_complexity)]
    pub(crate) fn masking_active_mask_editor(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        subject_input: &Option<(AssetId, std::path::PathBuf)>,
        subject_busy: bool,
        mask_action: &mut Option<MaskAction>,
    ) {
        {
            ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE).max(80.0);
            let fine = ui.input(|i| {
                self.settings_flow
                    .keymap
                    .gesture_active(MouseGesture::FineAdjust, i.modifiers)
            });
            let mut changed = false;
            let mut comp_action: Option<ComponentAction> = None;

            if !crate::v2::enabled(ui.ctx()) {
                ui.horizontal(|ui| {
                    if ui.button("Delete mask").clicked() {
                        *mask_action = Some(MaskAction::Delete);
                    }
                    let m = &mut self.develop.working_mut().masks[idx];
                    changed |= toggle(ui, &mut m.invert, "Invert")
                        .on_hover_text("Adjust everywhere the mask does not cover")
                        .changed();
                });
            }

            let ncomp = self.develop.working().masks[idx].components.len();
            let ci = self
                .mask_edit()
                .as_ref()
                .map_or(0, |e| e.active_component)
                .min(ncomp.saturating_sub(1));
            let gallery = crate::v2::enabled(ui.ctx());
            let mut properties = |ui: &mut egui::Ui| {
                // --- component list (Lightroom's combine model) ---
                if !gallery {
                    ui.strong("Components");
                    ui.horizontal_wrapped(|ui| {
                        for c in 0..ncomp {
                            let comp = &self.develop.working().masks[idx].components[c];
                            let label = if c == 0 {
                                geometry_label(&comp.geometry).to_string()
                            } else {
                                format!(
                                    "{} {}",
                                    combine_op_label(comp.op),
                                    geometry_label(&comp.geometry)
                                )
                            };
                            if ui.selectable_label(ci == c, label).clicked() {
                                comp_action = Some(ComponentAction::Select(c));
                            }
                        }
                    });
                }
                // New components default to Add. A non-base component owns the
                // operation on all coverage accumulated before that component.
                let operations: &[_] = if gallery {
                    &[CombineOp::Add]
                } else {
                    &[CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect]
                };
                for &op in operations {
                    if let Some(action) = self.component_operation_menu(
                        ui,
                        idx,
                        op,
                        subject_input.clone(),
                        subject_busy,
                        gallery,
                    ) {
                        comp_action = Some(action);
                    }
                }
                if gallery && ci > 0 {
                    let op = &mut self.develop.working_mut().masks[idx].components[ci].op;
                    ui.strong("Combine");
                    if let Some(next) = crate::v2::segment_icons(
                        ui,
                        ui.id().with("component operation"),
                        *op,
                        &[
                            (CombineOp::Add, "Add"),
                            (CombineOp::Subtract, "Subtract"),
                            (CombineOp::Intersect, "Intersect"),
                        ],
                        Some(crate::app_mask::draw_operation),
                    ) {
                        changed |= *op != next;
                        *op = next;
                    }
                }
                if !gallery && ncomp > 1 && ui.button("Remove component").clicked() {
                    comp_action = Some(ComponentAction::Delete);
                }
                changed |= slider(
                    ui,
                    "Opacity",
                    &mut self.develop.working_mut().masks[idx].opacity,
                    0.0..=1.0,
                    1.0,
                    fine,
                );
            };
            if gallery {
                crate::v2::section(ui, "Mask properties", true, properties)
            } else {
                properties(ui);
            } // --- active component: combine op, invert, geometry controls ---
            changed |= self.masking_active_component(ui, idx, ci, ncomp, fine);

            // --- local adjustments (reuse the develop slider widgets) ---
            if !crate::v2::enabled(ui.ctx()) {
                for section in ["Light", "Color", "Detail"] {
                    changed |= self.masking_local_adjustments(ui, idx, fine, section);
                }
            }

            if changed {
                if let Some(edit) = self.mask_edit_mut() {
                    edit.overlay = None;
                }
                self.stage_working(DevelopAction::Mask);
            }

            match comp_action {
                Some(ComponentAction::Select(c)) => {
                    if let Some(edit) = self.mask_edit_mut() {
                        edit.active_component = c;
                        edit.handle_drag = None;
                        edit.overlay = None;
                    }
                }
                Some(ComponentAction::Add(g, op)) => self.add_component(g, op),
                Some(ComponentAction::Delete) => self.delete_active_component(),
                None => {}
            }
        }
    }

    /// The active component's controls: combine op, invert, brush/geometry
    /// params, and range refinement. Returns whether anything changed.
    fn masking_active_component(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        ci: usize,
        ncomp: usize,
        fine: bool,
    ) -> bool {
        let mut changed = false;
        if ci < ncomp {
            if ci > 0 && !crate::v2::enabled(ui.ctx()) {
                let mut op = self.develop.working().masks[idx].components[ci].op;
                crate::v2::labeled_dropdown("Combine")
                    .selected_text(combine_op_label(op))
                    .show_ui(ui, |ui| {
                        for o in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
                            ui.selectable_value(&mut op, o, combine_op_label(o));
                        }
                    });
                if op != self.develop.working().masks[idx].components[ci].op {
                    self.develop.working_mut().masks[idx].components[ci].op = op;
                    changed = true;
                }
            }
            if !crate::v2::enabled(ui.ctx())
                || self.develop.working().masks[idx].components[ci].invert
            {
                changed |= toggle(
                    ui,
                    &mut self.develop.working_mut().masks[idx].components[ci].invert,
                    "Invert this component",
                )
                .changed();
            }

            if crate::v2::enabled(ui.ctx()) {
                let geometry = &self.develop.working().masks[idx].components[ci].geometry;
                if !matches!(geometry, MaskGeometry::Raster { .. }) {
                    let title = geometry_label(geometry);
                    crate::v2::section(ui, &format!("{title} properties"), true, |ui| {
                        changed |= self.mask_tool_controls(ui, idx, ci, fine);
                    });
                }
            } else {
                changed |= self.mask_tool_controls(ui, idx, ci, fine);
            }
            ui.separator();
            changed |= tools::refine(
                ui,
                &mut self.develop.working_mut().masks[idx].components[ci].range,
                fine,
            );
        }
        changed
    }
    /// The active mask's local adjustment sliders (tone, colour, grading,
    /// effects, detail). Returns whether any slider changed.
    pub(crate) fn masking_local_adjustments(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        fine: bool,
        section: &str,
    ) -> bool {
        let mut changed = false;
        let gallery = crate::v2::enabled(ui.ctx());
        let d = LocalAdjustments::default();
        let a = &mut self.develop.working_mut().masks[idx].adjustments;
        if section == "Light" {
            if !gallery {
                ui.separator();
                ui.label("Adjustments");
            }
            changed |= slider(
                ui,
                "Exposure",
                &mut a.exposure,
                -5.0..=5.0,
                d.exposure,
                fine,
            );
            changed |= slider(
                ui,
                "Contrast",
                &mut a.contrast,
                -100.0..=100.0,
                d.contrast,
                fine,
            );
            changed |= slider(
                ui,
                "Highlights",
                &mut a.highlights,
                -100.0..=100.0,
                d.highlights,
                fine,
            );
            changed |= slider(
                ui,
                "Shadows",
                &mut a.shadows,
                -100.0..=100.0,
                d.shadows,
                fine,
            );
            changed |= slider(ui, "Whites", &mut a.whites, -100.0..=100.0, d.whites, fine);
            changed |= slider(ui, "Blacks", &mut a.blacks, -100.0..=100.0, d.blacks, fine);
        } else if section == "Color" {
            // Lightroom's mask "Color" group. Temp/Tint are relative
            // −100..+100 shifts here, not the global panel's absolute Kelvin —
            // a mask has no illuminant of its own to be absolute about. The
            // labels "Tint" and "Dehaze" repeat the global panel's, which is
            // safe (and already the pattern for Exposure/Contrast/…):
            // `develop_controls` returns into this panel instead of drawing the
            // global sliders, so the two never render in the same frame.
            if !gallery {
                ui.separator();
                ui.label("Color");
            }
            changed |= slider(ui, "Temp", &mut a.temp, -100.0..=100.0, d.temp, fine);
            changed |= slider(ui, "Tint", &mut a.tint, -100.0..=100.0, d.tint, fine);
            changed |= slider(ui, "Hue", &mut a.hue, -100.0..=100.0, d.hue, fine);
            changed |= slider(
                ui,
                "Vibrance",
                &mut a.vibrance,
                -100.0..=100.0,
                d.vibrance,
                fine,
            );
            changed |= slider(
                ui,
                "Saturation",
                &mut a.saturation,
                -100.0..=100.0,
                d.saturation,
                fine,
            );

            ui.separator();
            ui.label("Color Grading");
            changed |= color_grading_controls(
                ui,
                &mut a.color_grade,
                self.preview_state.grade_band_mut(),
                fine,
            );
        } else {
            ui.separator();
            ui.label("Effects");
            changed |= slider(ui, "Dehaze", &mut a.dehaze, -100.0..=100.0, d.dehaze, fine);

            ui.separator();
            if !gallery {
                ui.label("Detail");
            }
            changed |= slider(
                ui,
                "Local Sharpness",
                &mut a.sharpness,
                0.0..=100.0,
                d.sharpness,
                fine,
            );
            if slider(ui, "Local Noise", &mut a.noise, 0.0..=100.0, d.noise, fine) {
                rpe_core::develop::use_current_noise_filters(self.develop.working_mut());
                changed = true;
            }
        }

        changed
    }
}
