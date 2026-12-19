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
                "Keep strokes inside edges by matching the color under the brush center",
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

        changed
    }
}

pub(super) fn refine(ui: &mut egui::Ui, slot: &mut Option<RangeMask>, fine: bool) -> bool {
    if crate::v2::enabled(ui.ctx()) {
        let mut changed = false;
        ui.collapsing("Refine", |ui| {
            let mut draft = (*slot).unwrap_or_default();
            if controls(ui, &mut draft, fine) {
                *slot = Some(draft);
                changed = true;
            }
            if slot.is_some() && ui.button("Clear refinement").clicked() {
                *slot = None;
                changed = true;
            }
        });
        changed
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

    changed
}
