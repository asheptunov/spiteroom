//! Touch crop controls and the full-frame overlay.

use super::{
    crop_edit::{screen_rect, CropEdit},
    edit_history::EditHistory,
};
use eframe::egui::{
    self, pos2, vec2, Color32, Mesh, Painter, Rect, RichText, Stroke, StrokeKind, TextureId, Ui,
};
use rpe_core::{
    crop::{AspectRatio, Handle, MAX_STRAIGHTEN},
    Crop, Orientation,
};

pub(super) enum Command {
    Continue,
    Render,
    Apply,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyCommand {
    Enter,
    Apply,
    Cancel,
    Flip,
    Undo,
    Redo,
}

/// Use the desktop crop defaults on the canvas and preserve widget keyboard
/// editing and the aspect picker's Escape dismissal.
pub(super) fn keyboard(
    ctx: &egui::Context,
    canvas: Option<egui::Id>,
    raw: &mut egui::RawInput,
    active: bool,
) -> Option<KeyCommand> {
    if ctx.any_popup_open() {
        return None;
    }
    let widget_focused = ctx.memory(|memory| memory.focused().is_some_and(|id| Some(id) != canvas));
    let (key, command) = raw.events.iter().find_map(|event| {
        let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = *event
        else {
            return None;
        };
        use egui::Key;
        if key == Key::Escape && active && !modifiers.any() {
            return Some((key, KeyCommand::Cancel));
        }
        if widget_focused {
            return None;
        }
        let command = match (active, key) {
            (false, Key::R) if !modifiers.any() => KeyCommand::Enter,
            (true, Key::Enter | Key::R) if !modifiers.any() => KeyCommand::Apply,
            (true, Key::X) if !modifiers.any() => KeyCommand::Flip,
            (true, Key::Z) if modifiers.command && !modifiers.alt && modifiers.shift => {
                KeyCommand::Redo
            }
            (true, Key::Z) if modifiers.command && !modifiers.alt => KeyCommand::Undo,
            _ => return None,
        };
        Some((key, command))
    })?;
    raw.events.retain(|event| !matches!(event, egui::Event::Key { key: event_key, .. } if *event_key == key)
        && !matches!(event, egui::Event::Text(text) if (key == egui::Key::R && text.eq_ignore_ascii_case("r")) || (key == egui::Key::X && text.eq_ignore_ascii_case("x"))));
    Some(command)
}

pub(super) fn controls(
    ui: &mut Ui,
    edit: &mut CropEdit,
    history: &mut EditHistory,
    aspect: f32,
    ready: bool,
) -> Command {
    let mut command = Command::Continue;
    // Keep the modal actions fixed above the scrolling controls at every size.
    ui.horizontal(|ui| {
        ui.label(RichText::new("Crop").size(18.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_sized(
                    [62.0, 44.0],
                    egui::Button::new("Apply").fill(Color32::from_gray(84)),
                )
                .clicked()
            {
                command = Command::Apply;
            }
            if ui
                .add_sized(
                    [68.0, 44.0],
                    egui::Button::new("Cancel").stroke(Stroke::new(1.0, Color32::LIGHT_RED)),
                )
                .clicked()
            {
                command = Command::Cancel;
            }
        });
    });
    ui.separator();
    ui.add_enabled_ui(ready, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("crop-controls")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled_ui(history.can_undo(), |ui| {
                            ui.add_sized([50., 44.], egui::Button::new("Undo"))
                        })
                        .inner
                        .clicked()
                    {
                        if edit.undo(history, false) {
                            command = Command::Render;
                        }
                    }
                    if ui
                        .add_enabled_ui(history.can_redo(), |ui| {
                            ui.add_sized([50., 44.], egui::Button::new("Redo"))
                        })
                        .inner
                        .clicked()
                    {
                        if edit.undo(history, true) {
                            command = Command::Render;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized([58., 44.], egui::Button::new("Reset"))
                            .clicked()
                        {
                            edit.reset(history);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Aspect");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(
                                edit.ratio.is_some_and(AspectRatio::is_flippable),
                                |ui| ui.add_sized([44., 44.], egui::Button::new("Flip")),
                            )
                            .inner
                            .on_hover_text("Swap crop width and height")
                            .clicked()
                        {
                            edit.flip_ratio(history, aspect);
                        }
                        let mut selected = edit.ratio;
                        egui::ComboBox::from_id_salt("aspect-ratio")
                            .width(110.)
                            .selected_text(
                                selected.map_or_else(|| "Free".to_owned(), AspectRatio::label),
                            )
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut selected, None, "Free");
                                for ratio in AspectRatio::PRESETS {
                                    ui.selectable_value(&mut selected, Some(ratio), ratio.label());
                                }
                                if let Some(ratio) = edit
                                    .ratio
                                    .filter(|ratio| !AspectRatio::PRESETS.contains(ratio))
                                {
                                    ui.selectable_value(&mut selected, Some(ratio), ratio.label());
                                }
                            });
                        if edit.ratio != selected {
                            edit.set_ratio(history, selected, aspect);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Straighten");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized([60., 44.], egui::Button::selectable(edit.ruler, "Ruler"))
                            .on_hover_text("Draw a line along a horizontal or vertical edge")
                            .clicked()
                        {
                            edit.ruler = !edit.ruler;
                        }
                    });
                });
                let mut angle = CropEdit::crop(history).angle;
                let response = ui
                    .scope(|ui| {
                        ui.spacing_mut().slider_width = (ui.available_width() - 72.0).max(70.0);
                        ui.add(
                            egui::Slider::new(&mut angle, -MAX_STRAIGHTEN..=MAX_STRAIGHTEN)
                                .suffix("°")
                                .fixed_decimals(2),
                        )
                    })
                    .inner;
                if response.changed() {
                    edit.angle(history, angle, aspect);
                }
                if !response.dragged() && !response.has_focus() || response.drag_stopped() {
                    edit.finish_angle(history);
                }
                if edit.ruler {
                    ui.label(RichText::new("Draw a line along an edge to level the photo.").weak());
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for (label, delta) in [
                        ("Rotate left", Orientation::Rotate270),
                        ("Rotate right", Orientation::Rotate90),
                        ("Flip horizontal", Orientation::MirrorHorizontal),
                        ("Flip vertical", Orientation::MirrorVertical),
                    ] {
                        if ui
                            .add_sized([104., 44.], egui::Button::new(label))
                            .clicked()
                        {
                            edit.orient(history, delta);
                            command = Command::Render;
                        }
                    }
                });
            })
    });
    command
}

/// The engine straightens clockwise around the crop center. Keep the guide
/// axis aligned while rotating all four vertices of the uncropped texture.
pub(super) fn paint_image(painter: &Painter, texture: TextureId, image: Rect, crop: Crop) {
    let center = screen_rect(image, crop).center();
    let rotation = egui::emath::Rot2::from_angle(crop.angle.to_radians());
    let mut mesh = Mesh::with_texture(texture);
    mesh.add_rect_with_uv(
        image,
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        Color32::WHITE,
    );
    for vertex in &mut mesh.vertices {
        vertex.pos = center + rotation * (vertex.pos - center);
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub(super) fn paint_overlay(
    painter: &Painter,
    bounds: Rect,
    image: Rect,
    edit: &CropEdit,
    crop: Crop,
) {
    let painter = painter.with_clip_rect(bounds);
    let rect = screen_rect(image, crop);
    let outer = bounds.union(image);
    for band in [
        Rect::from_min_max(outer.min, pos2(outer.right(), rect.top())),
        Rect::from_min_max(pos2(outer.left(), rect.bottom()), outer.max),
        Rect::from_min_max(pos2(outer.left(), rect.top()), rect.left_bottom()),
        Rect::from_min_max(rect.right_top(), pos2(outer.right(), rect.bottom())),
    ] {
        if band.is_positive() {
            painter.rect_filled(band, 0., Color32::from_black_alpha(120));
        }
    }
    let steps = if edit.straightening() { 10 } else { 3 };
    let stroke = Stroke::new(1.0, Color32::from_white_alpha(105));
    for i in 1..steps {
        let t = i as f32 / steps as f32;
        let x = egui::lerp(rect.x_range(), t);
        let y = egui::lerp(rect.y_range(), t);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], stroke);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], stroke);
    }
    painter.rect_stroke(
        rect,
        0.,
        Stroke::new(1.5, Color32::WHITE),
        StrokeKind::Inside,
    );
    for handle in Handle::RESIZE {
        let (x, y) = handle.anchor(&crop);
        let center = image.lerp_inside(vec2(x, y));
        painter.rect_filled(
            Rect::from_center_size(center, vec2(10., 10.)),
            1.,
            Color32::WHITE,
        );
    }
    if let Some(line) = edit.ruler_line() {
        painter.line_segment(line, Stroke::new(5., Color32::BLACK));
        painter.line_segment(line, Stroke::new(2., Color32::WHITE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Id, Key, Modifiers, RawInput};

    #[test]
    fn crop_keys_use_canvas_focus_and_consume_only_the_matched_event() {
        let ctx = Context::default();
        let canvas = Id::new("canvas");
        let field = Id::new("field");
        let mut raw = RawInput {
            events: vec![
                Event::Key {
                    key: Key::R,
                    physical_key: Some(Key::R),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                Event::Text("r".to_owned()),
            ],
            ..Default::default()
        };
        ctx.memory_mut(|m| m.request_focus(field));
        assert_eq!(keyboard(&ctx, Some(canvas), &mut raw, false), None);
        assert_eq!(raw.events.len(), 2);
        ctx.memory_mut(|m| m.request_focus(canvas));
        assert_eq!(
            keyboard(&ctx, Some(canvas), &mut raw, false),
            Some(KeyCommand::Enter)
        );
        assert!(raw.events.is_empty());
        raw.events.push(Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        assert_eq!(
            keyboard(&ctx, Some(canvas), &mut raw, true),
            Some(KeyCommand::Cancel)
        );
    }
}
