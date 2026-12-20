use std::hash::Hash;

use eframe::egui;

/// A hue/saturation wheel. Hue is the angle (0° points right, increasing
/// counter-clockwise) and saturation is the radius. Double-click resets
/// saturation while preserving hue.
pub fn color_wheel(
    ui: &mut egui::Ui,
    id_salt: impl Hash,
    hue: &mut f32,
    sat: &mut f32,
    size: f32,
) -> egui::Response {
    ui.push_id(id_salt, |ui| {
        let (rect, mut response) =
            ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), "Color wheel")
        });

        let center = rect.center();
        let radius = rect.width().min(rect.height()) * 0.5 - 2.0;
        let mut changed = false;
        if response.double_clicked() {
            *sat = 0.0;
            changed = true;
        } else if response.dragged() || response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let offset = pointer - center;
                *hue = (-offset.y).atan2(offset.x).to_degrees().rem_euclid(360.0);
                *sat = (offset.length() / radius * 100.0).clamp(0.0, 100.0);
                changed = true;
            }
        }
        if changed {
            response.mark_changed();
        }

        if ui.is_rect_visible(rect) {
            const SEGMENTS: u32 = 72;
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(center, egui::Color32::WHITE);
            for i in 0..=SEGMENTS {
                let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let point = center + egui::vec2(angle.cos(), -angle.sin()) * radius;
                let rgb = rpe_core::color::hsv_to_rgb(angle.to_degrees(), 1.0, 1.0);
                let color: egui::Color32 = wheel_color(rgb);
                mesh.colored_vertex(point, color);
            }
            for i in 0..SEGMENTS {
                mesh.add_triangle(0, i + 1, i + 2);
            }
            ui.painter().add(egui::Shape::mesh(mesh));
            ui.painter().circle_stroke(
                center,
                radius,
                egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.fg_stroke.color),
            );

            let angle = hue.to_radians();
            let knob = center + egui::vec2(angle.cos(), -angle.sin()) * (*sat / 100.0) * radius;
            ui.painter().circle_filled(knob, 5.0, egui::Color32::WHITE);
            ui.painter()
                .circle_stroke(knob, 5.0, egui::Stroke::new(1.5_f32, egui::Color32::BLACK));
        }

        response.on_hover_text("Drag to set the tint and its strength. Double-click to reset.")
    })
    .inner
}

// The wheel shows HSV display values. Linear-light conversion here previously
// lifted the intermediate channels twice and compressed the primary hues.
fn wheel_color(rgb: [f32; 3]) -> egui::Color32 {
    let [r, g, b] = rgb.map(|v| (v * 255.).round() as u8);
    egui::Color32::from_rgb(r, g, b)
}
#[test]
fn intermediate_wheel_channels_follow_display_values() {
    assert_eq!(
        wheel_color([1., 0.5, 0.]),
        egui::Color32::from_rgb(255, 128, 0)
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    #[derive(Default)]
    struct State {
        hue: f32,
        sat: f32,
    }

    #[test]
    fn drag_sets_hue_and_saturation_and_double_click_resets() {
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, state: &mut State| {
                color_wheel(ui, "test", &mut state.hue, &mut state.sat, 120.0);
            },
            State::default(),
        );
        harness.set_size(egui::vec2(180.0, 180.0));
        harness.run();
        let rect = harness.get_by_label("Color wheel").rect();
        let start = rect.center();
        let end = egui::pos2(rect.center().x, rect.top() + 3.0);
        for event in [
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerMoved(end),
            egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ] {
            harness.event(event);
            harness.step();
        }
        assert!((harness.state().hue - 90.0).abs() < 3.0);
        assert!(harness.state().sat > 90.0);

        let events = &mut harness.input_mut().events;
        events.push(egui::Event::PointerMoved(end));
        for _ in 0..2 {
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
        }
        harness.run();
        assert_eq!(harness.state().sat, 0.0);
    }
}
