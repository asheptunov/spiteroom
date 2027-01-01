//! Place new geometry on the preview without editing the document until release.
use super::*;
use egui::{Color32, Pos2, Rect, Stroke};

pub(super) fn interact(app: &mut RpeApp, ui: &mut egui::Ui, image: Rect, area: Rect) -> bool {
    let Some(draft) = app.mask_edit_mut().and_then(|edit| edit.placement.as_mut()) else {
        return false;
    };
    let target = area.intersect(image);
    let response = ui.interact(target, ui.id().with("place mask"), egui::Sense::drag());
    if ui.input(|i| {
        !i.focused
            || i.events
                .iter()
                .any(|e| matches!(e, egui::Event::PointerGone))
    }) {
        draft.start = None;
        return true;
    }
    if ui.input(|i| i.pointer.primary_pressed()) {
        draft.start = ui
            .input(|i| i.pointer.press_origin())
            .filter(|p| response.is_pointer_button_down_on() && target.contains(*p));
    }
    if response.contains_pointer() || draft.start.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let (pos, released) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_released()));
    let Some((start, end)) = draft.start.zip(pos.map(|p| image.clamp(p))) else {
        if released {
            draft.start = None;
        }
        ui.painter_at(area).text(
            area.center_bottom() - egui::vec2(0., 18.),
            egui::Align2::CENTER_BOTTOM,
            "Drag to place mask · Esc to cancel",
            egui::TextStyle::Body.resolve(ui.style()),
            ui.visuals().strong_text_color(),
        );
        return true;
    };
    let bounds = Rect::from_two_pos(start, end);
    if !released {
        let painter = ui.painter_at(area);
        let stroke = Stroke::new(1.5, Color32::WHITE);
        match draft.geometry {
            MaskGeometry::Linear { .. } => {
                painter.line_segment([start, end], stroke);
            }
            MaskGeometry::Radial { .. } => {
                painter.add(egui::Shape::ellipse_stroke(
                    bounds.center(),
                    bounds.size() * 0.5,
                    stroke,
                ));
            }
            _ => {
                painter.rect_stroke(bounds, 0., stroke, egui::StrokeKind::Middle);
            }
        }
        return true;
    }
    draft.start = None;
    if let Some(geometry) = geometry_on_release(&draft.geometry, image, start, end) {
        app.add_geometry_mask(geometry);
    }
    true
}

fn geometry_on_release(
    kind: &MaskGeometry,
    image: Rect,
    start: Pos2,
    end: Pos2,
) -> Option<MaskGeometry> {
    if start.distance(end) < 4. {
        return None;
    }
    let bounds = Rect::from_two_pos(start, end);
    match kind {
        MaskGeometry::Linear { .. } => Some(MaskGeometry::Linear {
            start: img_uv(image, start),
            end: img_uv(image, end),
        }),
        MaskGeometry::Radial { feather, .. } if bounds.width() >= 2. && bounds.height() >= 2. => {
            Some(MaskGeometry::Radial {
                center: img_uv(image, bounds.center()),
                radius: [
                    bounds.width() / image.width() * 0.5,
                    bounds.height() / image.height() * 0.5,
                ],
                angle: 0.,
                feather: *feather,
            })
        }
        MaskGeometry::Rect { feather, .. } if bounds.width() >= 2. && bounds.height() >= 2. => {
            Some(MaskGeometry::Rect {
                min: img_uv(image, bounds.min),
                max: img_uv(image, bounds.max),
                feather: *feather,
            })
        }
        _ => None,
    }
}

#[test]
fn drag_places_a_single_mask_and_escape_discards_an_unfinished_draft() {
    use egui::{pos2, vec2, Event, PointerButton};
    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.start_geometry_mask(default_radial_geometry());
    let image = Rect::from_min_size(pos2(0., 0.), vec2(200., 100.));
    let mut h = egui_kittest::Harness::new_ui_state(
        move |ui, app| {
            interact(app, ui, image, image);
            app.record_history(ui.ctx());
        },
        app,
    );
    let start = pos2(40., 20.);
    let end = pos2(160., 80.);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(Event::PointerMoved(start));
    h.step();
    h.event(press(start, true));
    h.step();
    h.event(Event::PointerMoved(end));
    h.step();
    assert!(h.state().develop.working().masks.is_empty());
    h.event(press(end, false));
    h.step();
    let masks = &h.state().develop.working().masks;
    assert_eq!(masks.len(), 1);
    assert_eq!(
        masks[0].components[0].geometry,
        MaskGeometry::Radial {
            center: [0.5, 0.5],
            radius: [0.3, 0.3],
            angle: 0.,
            feather: 0.5,
        }
    );
    h.state_mut().undo();
    assert!(h.state().develop.working().masks.is_empty());

    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.start_geometry_mask(default_linear_geometry());
    let mut full = crate::a11y_harness::launch(app, true);
    full.key_press(egui::Key::Escape);
    crate::a11y_harness::settle(&mut full);
    assert!(full.state().mask_edit().unwrap().placement.is_none());
    assert!(full.state().develop.working().masks.is_empty());
}

#[test]
fn lost_input_never_completes_a_previous_mask_drag() {
    use egui::{pos2, vec2, Event, PointerButton};
    for pointer_gone in [false, true] {
        let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
        app.start_geometry_mask(default_linear_geometry());
        let image = Rect::from_min_size(pos2(0., 0.), vec2(200., 100.));
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app| {
                interact(app, ui, image, image);
            },
            app,
        );
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let start = pos2(40., 20.);
        let end = pos2(155., 65.);
        h.event(Event::PointerMoved(start));
        h.step();
        h.event(button(start, true));
        h.step();
        assert_eq!(
            h.state()
                .mask_edit()
                .unwrap()
                .placement
                .as_ref()
                .unwrap()
                .start,
            Some(start)
        );
        if pointer_gone {
            h.event(Event::PointerGone);
        } else {
            h.input_mut().focused = false;
        }
        h.step();
        assert!(h
            .state()
            .mask_edit()
            .unwrap()
            .placement
            .as_ref()
            .unwrap()
            .start
            .is_none());
        h.input_mut().focused = true;
        h.event(Event::PointerMoved(end));
        h.step();
        h.event(button(end, false));
        h.step();
        assert!(h.state().develop.working().masks.is_empty());
    }
}
