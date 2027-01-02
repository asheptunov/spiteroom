use super::*;

impl RpeApp {
    pub(super) fn mask_tool_controls(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        ci: usize,
        fine: bool,
    ) -> bool {
        let mut changed = false;
        let is_brush = matches!(
            self.develop.working_mut().masks[idx].components[ci].geometry,
            MaskGeometry::Brush { .. }
        );
        if is_brush {
            if !crate::v2::enabled(ui.ctx()) {
                ui.label("Brush");
            }
            let bd = BrushParams::default();
            // `brush` (mask_edit) and the masks Vec are disjoint fields.
            let brush = &mut self.mask_edit_mut().expect("masking").brush;
            let mut adjusting = false;
            for (label, value, low, high, default) in [
                (
                    "Size",
                    &mut brush.size,
                    crate::app_mask::MIN_BRUSH_SIZE,
                    crate::app_mask::MAX_BRUSH_SIZE,
                    bd.size,
                ),
                ("Feather", &mut brush.feather, 0., 1., bd.feather),
                ("Flow", &mut brush.flow, 0., 1., bd.flow),
                ("Density", &mut brush.density, 0., 1., bd.density),
            ] {
                let (edited, r) = crate::widgets_sliders::slider_with_response(
                    ui,
                    label,
                    value,
                    low..=high,
                    default,
                    fine,
                );
                adjusting |= edited || r.is_pointer_button_down_on();
            }
            if adjusting {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("brush-preview"), true));
                ui.ctx().request_repaint();
            }
            toggle(ui, &mut brush.erase, "Erase")
                .on_hover_text("Subtract strokes from this component");
            toggle(ui, &mut brush.auto_mask, "Auto Mask").on_hover_text(
                "Keep strokes inside edges by matching the color under the brush center",
            );
        } else {
            match &mut self.develop.working_mut().masks[idx].components[ci].geometry {
                MaskGeometry::Linear { start, end } => {
                    let delta = egui::Pos2::from(*end) - egui::Pos2::from(*start);
                    let mut width = delta.length();
                    let mut angle = (-delta.x).atan2(delta.y).to_degrees();
                    changed |= slider(ui, "Gradient width", &mut width, 0.001..=2., 0.3, fine);
                    changed |= slider(ui, "Mask angle", &mut angle, -180.0..=180., 0., fine);
                    if changed {
                        set_gradient(start, end, width, angle);
                    }
                }
                MaskGeometry::Radial {
                    feather,
                    radius,
                    angle,
                    ..
                } => {
                    changed |= slider(ui, "Radius X", &mut radius[0], 0.001..=2., 0.3, fine);
                    changed |= slider(ui, "Radius Y", &mut radius[1], 0.001..=2., 0.3, fine);
                    changed |= slider(ui, "Mask angle", angle, -180.0..=180., 0., fine);
                    changed |= slider(ui, "Feather", feather, 0.0..=1.0, 0.5, fine);
                }
                MaskGeometry::Rect { feather, .. } => {
                    changed |= slider(ui, "Feather", feather, 0.0..=1.0, 0.0, fine);
                }
                _ => {}
            }
        }

        changed
    }
}

fn set_gradient(start: &mut [f32; 2], end: &mut [f32; 2], width: f32, angle: f32) {
    let (sin, cos) = angle.to_radians().sin_cos();
    for (axis, dir) in [-sin, cos].into_iter().enumerate() {
        let center = (start[axis] + end[axis]) * 0.5;
        let offset = dir * width * 0.5;
        start[axis] = center - offset;
        end[axis] = center + offset;
    }
}

#[test]
fn linear_controls_keep_gradient_midpoint() {
    let (mut a, mut b) = ([0.3, 0.1], [0.3, 0.5]);
    set_gradient(&mut a, &mut b, 0.8, 90.);
    assert!((a[0] - 0.7).abs() < 1e-5 && (b[0] + 0.1).abs() < 1e-5);
    assert!((a[1] - 0.3).abs() < 1e-5 && (b[1] - 0.3).abs() < 1e-5);
}

pub(super) fn refine(ui: &mut egui::Ui, slot: &mut Option<RangeMask>, fine: bool) -> bool {
    if crate::v2::enabled(ui.ctx()) {
        let mut changed = false;
        let enabled = slot.is_some();
        let mut reset = false;
        crate::v2::section_action(
            ui,
            "Refine",
            false,
            |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(32.);
                    reset = ui
                        .add_enabled(enabled, egui::Button::new("Reset"))
                        .on_hover_text("Remove the range refinement")
                        .clicked();
                });
            },
            |ui| {
                let mut draft = (*slot).unwrap_or_default();
                if controls(ui, &mut draft, fine) {
                    *slot = Some(draft);
                    changed = true;
                }
            },
        );
        if reset {
            *slot = None;
        }
        changed || reset
    } else {
        let mut has_range = slot.is_some();
        let mut changed = toggle(ui, &mut has_range, "Range")
            .on_hover_text("Keep coverage only where the pixel's luminance/color is in range")
            .changed();
        if changed {
            *slot = has_range.then(RangeMask::default);
        }
        if let Some(range) = slot {
            changed |= controls(ui, range, fine);
        }
        changed
    }
}

fn controls(ui: &mut egui::Ui, range: &mut RangeMask, fine: bool) -> bool {
    let mut changed = false;
    let mut channel = range.channel;
    if crate::v2::enabled(ui.ctx()) {
        if let Some(next) = crate::v2::channels(
            ui,
            ui.id().with("channel"),
            channel,
            &[
                (RangeChannel::Luminance, "Luma"),
                (RangeChannel::Red, "Red"),
                (RangeChannel::Green, "Green"),
                (RangeChannel::Blue, "Blue"),
            ],
        ) {
            channel = next;
        }
    } else {
        crate::v2::labeled_dropdown("Channel")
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
    }
    if channel != range.channel {
        range.channel = channel;
        changed = true;
    }
    changed |= slider(ui, "Low", &mut range.low, 0.0..=1.0, 0.0, fine);
    changed |= slider(ui, "High", &mut range.high, 0.0..=1.0, 1.0, fine);
    changed |= slider(
        ui,
        if crate::v2::enabled(ui.ctx()) {
            "Feather"
        } else {
            "Range feather"
        },
        &mut range.feather,
        0.0..=1.0,
        0.25,
        fine,
    );

    changed
}
