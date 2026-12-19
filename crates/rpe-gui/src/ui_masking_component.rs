//! `impl RpeApp` methods for the active mask component editor and local adjustment sliders.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
use crate::v2::toggle;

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

            changed |= slider(
                ui,
                "Opacity",
                &mut self.develop.working_mut().masks[idx].opacity,
                0.0..=1.0,
                1.0,
                fine,
            );

            // --- component list (Lightroom's combine model) ---
            ui.separator();
            ui.label(egui::RichText::new("Components").strong());
            let ncomp = self.develop.working().masks[idx].components.len();
            let ci = self
                .mask_edit()
                .as_ref()
                .map_or(0, |e| e.active_component)
                .min(ncomp.saturating_sub(1));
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
            // Each operation is a compact menu whose choices create a component
            // with that operation preset. This keeps the Lightroom workflow
            // discoverable without expanding the panel by one row per operation.
            for op in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
                if let Some(action) =
                    self.component_operation_menu(ui, idx, op, subject_input.clone(), subject_busy)
                {
                    comp_action = Some(action);
                }
            }
            if ncomp > 1 && ui.button("Remove component").clicked() {
                comp_action = Some(ComponentAction::Delete);
            }

            // --- active component: combine op, invert, geometry controls ---
            changed |= self.masking_active_component(ui, idx, ci, ncomp, fine);

            // --- local adjustments (reuse the develop slider widgets) ---
            if !crate::v2::enabled(ui.ctx()) {
                for section in ["Light", "Color", "Detail"] {
                    changed |= self.masking_local_adjustments(ui, idx, fine, section);
                }
            }

            if changed {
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
            if ci > 0 {
                let mut op = self.develop.working().masks[idx].components[ci].op;
                egui::ComboBox::from_label("Combine")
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

            let is_brush = matches!(
                self.develop.working_mut().masks[idx].components[ci].geometry,
                MaskGeometry::Brush { .. }
            );
            if is_brush {
                ui.label("Brush");
                let bd = BrushParams::default();
                // `brush` (mask_edit) and the masks Vec are disjoint fields.
                let brush = &mut self.mask_edit_mut().expect("masking").brush;
                slider(ui, "Size", &mut brush.size, 0.005..=0.5, bd.size, fine);
                slider(
                    ui,
                    "Feather",
                    &mut brush.feather,
                    0.0..=1.0,
                    bd.feather,
                    fine,
                );
                slider(ui, "Flow", &mut brush.flow, 0.0..=1.0, bd.flow, fine);
                slider(
                    ui,
                    "Density",
                    &mut brush.density,
                    0.0..=1.0,
                    bd.density,
                    fine,
                );
                toggle(ui, &mut brush.erase, "Erase")
                    .on_hover_text("Subtract strokes from this component");
                toggle(ui, &mut brush.auto_mask, "Auto Mask").on_hover_text(
                    "Auto Mask — limit each dab to colors like the one under the brush \
                         center, so strokes stop at edges",
                );
            } else {
                ui.small("Drag the handles on the photo to position it.");
                match &mut self.develop.working_mut().masks[idx].components[ci].geometry {
                    MaskGeometry::Radial { feather, .. } => {
                        changed |= slider(ui, "Feather", feather, 0.0..=1.0, 0.5, fine);
                    }
                    MaskGeometry::Rect { feather, .. } => {
                        changed |= slider(ui, "Feather", feather, 0.0..=1.0, 0.0, fine);
                    }
                    _ => {}
                }
            }

            // --- range refinement (luminance/color) ---
            ui.separator();
            let mut has_range = self.develop.working().masks[idx].components[ci]
                .range
                .is_some();
            let refine = if crate::v2::enabled(ui.ctx()) {
                "Refine by luminance or color"
            } else {
                "Range"
            };
            if toggle(ui, &mut has_range, refine)
                .on_hover_text("Keep coverage only where the pixel's luminance/color is in range")
                .changed()
            {
                self.develop.working_mut().masks[idx].components[ci].range =
                    has_range.then(RangeMask::default);
                changed = true;
            }
            if let Some(range) = &mut self.develop.working_mut().masks[idx].components[ci].range {
                let mut channel = range.channel;
                egui::ComboBox::from_label("Channel")
                    .selected_text(range_channel_label(channel))
                    .show_ui(ui, |ui| {
                        for ch in [
                            RangeChannel::Luminance,
                            RangeChannel::Red,
                            RangeChannel::Green,
                            RangeChannel::Blue,
                        ] {
                            ui.selectable_value(&mut channel, ch, range_channel_label(ch));
                        }
                    });
                if channel != range.channel {
                    range.channel = channel;
                    changed = true;
                }
                changed |= slider(ui, "Low", &mut range.low, 0.0..=1.0, 0.0, fine);
                changed |= slider(ui, "High", &mut range.high, 0.0..=1.0, 1.0, fine);
                changed |= slider(
                    ui,
                    "Range feather",
                    &mut range.feather,
                    0.0..=1.0,
                    0.25,
                    fine,
                );
            }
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
            changed |= slider(ui, "Local Noise", &mut a.noise, 0.0..=100.0, d.noise, fine);
        }

        changed
    }
}
