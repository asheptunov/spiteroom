use super::*;
use crate::app::tablet::{controls::local_adjustment, switch::toggle};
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
        toggle(
            ui,
            &mut self.brush.auto_mask,
            "Auto Mask",
            "Limit each stroke to colors similar to where it begins. Works with Paint and Erase.",
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    fn frame(
        ctx: &Context,
        state: &mut Masking,
        width: f32,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .show_inside(ui, |ui| state.brush_controls(ui, width > 440.));
            },
        )
    }

    #[test]
    fn auto_mask_switch_supports_touch_and_keyboard_at_tablet_panel_widths() {
        for width in [270., 620.] {
            let ctx = Context::default();
            let mut state = Masking {
                brush_target: Some(BrushTarget::New),
                ..Default::default()
            };
            let output = frame(&ctx, &mut state, width, vec![]);
            let rail = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Rect(rect) if rect.rect.size() == vec2(46., 26.) => Some(rect.rect),
                    _ => None,
                })
                .expect("Auto Mask switch");
            assert!(rail.left() >= 0. && rail.right() <= width);
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text() == "Auto Mask")));
            let label = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(text) if text.galley.text() == "Auto Mask" => {
                        Some(Rect::from_min_size(text.pos, text.galley.size()))
                    }
                    _ => None,
                })
                .unwrap();
            assert!(label.left() < 24.);
            let info = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(text) if text.galley.text() == "i" => {
                        Some(Rect::from_min_size(text.pos, text.galley.size()).center())
                    }
                    _ => None,
                })
                .expect("accessible information button");
            assert!(info.x > label.right() && info.x - label.right() < 44.);
            let position = rail.center();
            let event = |pressed| Event::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(
                &ctx,
                &mut state,
                width,
                vec![Event::PointerMoved(position), event(true)],
            );
            frame(&ctx, &mut state, width, vec![event(false)]);
            assert!(state.brush.auto_mask);
            let key = |pressed| Event::Key {
                key: egui::Key::Space,
                physical_key: Some(egui::Key::Space),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            frame(&ctx, &mut state, width, vec![key(true), key(false)]);
            assert!(
                !state.brush.auto_mask,
                "keyboard activates the focused switch"
            );
            let help_event = |pressed| Event::PointerButton {
                pos: info,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(
                &ctx,
                &mut state,
                width,
                vec![Event::PointerMoved(info), help_event(true)],
            );
            frame(&ctx, &mut state, width, vec![help_event(false)]);
            let help = frame(&ctx, &mut state, width, vec![]);
            assert!(help.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text().contains("Limit each stroke"))));
            let esc = Event::Key {
                key: egui::Key::Escape,
                physical_key: Some(egui::Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            frame(&ctx, &mut state, width, vec![esc]);
            assert!(!state.brush.auto_mask);
        }
    }
}
