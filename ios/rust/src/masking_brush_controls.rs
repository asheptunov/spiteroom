use super::*;
use crate::app::tablet::controls::local_adjustment;
use eframe::egui::{self, vec2, Button, Ui};

impl Masking {
    pub(super) fn brush_controls(&mut self, ui: &mut Ui, side_by_side: bool) {
        ui.horizontal(|ui| {
            let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            if ui
                .add_sized([half, 44.0], Button::selectable(!self.brush.erase, "Paint"))
                .clicked()
            {
                self.brush.erase = false;
            }
            if ui
                .add_enabled_ui(
                    matches!(self.brush_target, Some(BrushTarget::Existing(..))),
                    |ui| ui.add_sized([half, 44.0], Button::selectable(self.brush.erase, "Erase")),
                )
                .inner
                .clicked()
            {
                self.brush.erase = true;
            }
        });
        ui.weak("Paint with one finger or Apple Pencil. Use two fingers to zoom and pan.");
        let width = ui.available_width();
        let columns = if side_by_side { 2 } else { 1 };
        let column_width = (width - 12.0 * (columns - 1) as f32) / columns as f32;
        let mut row = egui::Rect::NOTHING;
        for (index, (label, value, range, description)) in [
            (
                "Size",
                &mut self.brush.size,
                1.0..=100.0,
                "Brush diameter as a percentage of the photo’s longest edge.",
            ),
            (
                "Feather",
                &mut self.brush.feather,
                0.0..=100.0,
                "Soften the edge of the brush.",
            ),
            (
                "Flow",
                &mut self.brush.flow,
                0.0..=100.0,
                "Amount of paint deposited as the brush moves.",
            ),
            (
                "Density",
                &mut self.brush.density,
                0.0..=100.0,
                "Maximum paint coverage for each stroke.",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if index % columns == 0 {
                row = ui
                    .allocate_exact_size(vec2(width, 88.0), egui::Sense::hover())
                    .0;
            }
            let column = egui::Rect::from_min_size(
                row.min + vec2((index % columns) as f32 * (column_width + 12.0), 0.0),
                vec2(column_width, 88.0),
            );
            local_adjustment(ui, column, label, value, range, description, self.fine);
        }
        ui.separator();
    }
}
