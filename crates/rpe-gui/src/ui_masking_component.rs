//! `impl RpeApp` methods for the active mask component editor and local adjustment sliders.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
use crate::v2::toggle;
#[path = "ui_mask_frame.rs"]
pub(crate) mod frame;
#[path = "ui_mask_tools.rs"]
mod tools;

const BLEND: &str = "Blend Local Noise";
const BLEND_HELP: &str = "Move Local Noise from the current result at 0 to full noise reduction at 100 without fading other adjustments on this mask.";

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
                if gallery {
                    let mask = &mut self.develop.working_mut().masks[idx];
                    if crate::app_mask::invert_button(ui, mask.invert) {
                        mask.invert = !mask.invert;
                        changed = true;
                    }
                }
                for op in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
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
                if ui.button("Duplicate component as mask").clicked() {
                    comp_action = Some(ComponentAction::Duplicate);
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
                Some(ComponentAction::Duplicate) => self.duplicate_mask_component(idx, ci),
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
            frame::notice(self, ui, (idx, ci));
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
                ui.separator();
            }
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
        let w = self.develop.working();
        let smooth_switch = rpe_core::develop::supports_smooth_vibrance(w)
            && rpe_core::develop::offers_v2_switch(w, w.smooth_vibrance);
        let current = self.develop.working().process_version == rpe_core::ProcessVersion::V2;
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
        } else if section == "Color" || section == "Color adjustments" {
            // Lightroom's mask "Color" group. Temp/Tint are relative
            // −300..+300 shifts here, not the global panel's absolute Kelvin —
            // a mask has no illuminant of its own to be absolute about. The
            // labels "Tint" and "Dehaze" repeat the global panel's, which is
            // safe (and already the pattern for Exposure/Contrast/…):
            // `develop_controls` returns into this panel instead of drawing the
            // global sliders, so the two never render in the same frame.
            if !gallery {
                ui.separator();
                ui.label("Color");
            }
            changed |= slider(ui, "Temp", &mut a.temp, -300.0..=300.0, d.temp, fine);
            changed |= slider(ui, "Tint", &mut a.tint, -300.0..=300.0, d.tint, fine);
            changed |= slider(ui, "Hue", &mut a.hue, -100.0..=100.0, d.hue, fine);
            if smooth_switch {
                changed |= crate::ui_process::smooth_vibrance(ui, &mut a.smooth_vibrance);
            }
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

            if gallery {
                return changed;
            }
            ui.separator();
            ui.label("Color Grading");
        }
        if section == "Color grading" || section == "Color" {
            changed |= color_grading_controls(
                ui,
                &mut a.color_grade,
                self.preview_state.grade_band_mut(),
                fine,
            );
        } else if section == "Detail" {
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
            let toggled = current
                && crate::v2::help(toggle(ui, &mut a.blend_noise, BLEND), BLEND_HELP).changed();
            let moved = slider(ui, "Local Noise", &mut a.noise, 0.0..=100.0, d.noise, fine);
            if moved || (toggled && a.noise > 0.) {
                rpe_core::develop::use_current_noise_filters(self.develop.working_mut());
            }
            changed |= moved || toggled;
        }

        changed
    }
}

#[cfg(test)]
mod noise_tests {
    use super::*;
    use crate::smoke_helpers::app_in_develop;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn mask_noise_blend_supports_focus_keyboard_and_undo() {
        for gallery in [false, true] {
            for theme in [egui::Theme::Light, egui::Theme::Dark] {
                let (mut app, _) = app_in_develop();
                app.enter_mask_mode();
                app.add_brush_mask();
                let mut h = Harness::new_ui_state(
                    |ui, app: &mut RpeApp| {
                        if app.masking_local_adjustments(ui, 0, false, "Detail") {
                            app.stage_working(DevelopAction::Mask);
                        }
                        app.record_history(ui.ctx());
                    },
                    app,
                );
                crate::v2::enable(&h.ctx, gallery);
                h.ctx.set_theme(theme);
                h.set_size(egui::vec2(265., 560.));
                h.run();
                assert!(h.query_by_label(BLEND).is_none());
                let app = h.state_mut();
                let edit = app.develop.working_mut();
                edit.upgrade_process();
                edit.noise_before_local = false;
                edit.masks[0].adjustments.noise = 25.;
                app.commit_edit();
                h.run();
                let ctrl = h.get_by_label(BLEND);
                assert!(ctrl.rect().right() <= 265.);
                ctrl.focus();
                h.run();
                assert!(h.query_by_label(BLEND_HELP).is_some());
                h.key_press(egui::Key::Space);
                h.run();
                let enabled = |app: &RpeApp| app.develop.working().masks[0].adjustments.blend_noise;
                assert!(enabled(h.state()));
                assert!(h.state().develop.working().noise_before_local);
                h.state_mut().undo();
                h.run();
                assert!(!enabled(h.state()));
                assert!(!h.state().develop.working().noise_before_local);
                h.state_mut().redo();
                h.run();
                assert!(enabled(h.state()));
                h.get_by_label(BLEND).click();
                h.run();
                assert!(!enabled(h.state()));
            }
        }
    }
}
