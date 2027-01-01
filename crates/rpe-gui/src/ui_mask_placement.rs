//! Place new geometry on the preview without editing the document until release.
use super::*;
use egui::{Color32, Pos2, Rect, Stroke};

pub(super) fn interact(app: &mut RpeApp, ui: &mut egui::Ui, image: Rect, area: Rect) -> bool {
    let Some(draft) = app.mask_edit_mut().and_then(|edit| edit.placement.as_mut()) else {
        return false;
    };
    let target = area;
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
    let Some((start, end)) = draft.start.zip(pos.map(|p| target.clamp(p))) else {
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
    let geometry = placement_geometry(&draft.geometry, image, start, end);
    if !released {
        let painter = ui.painter_at(area);
        let stroke = Stroke::new(1.5, Color32::WHITE);
        match draft.geometry {
            MaskGeometry::Linear { .. } => {
                if let Some(geometry) = geometry {
                    ui.scope(|ui| {
                        ui.set_clip_rect(area.intersect(ui.clip_rect()));
                        crate::ui_masking_list::paint_placement_coverage(app, ui, image, geometry);
                    });
                }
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
    if start.distance(end) >= 4. {
        if let Some(geometry) = geometry {
            app.add_geometry_mask(geometry);
        }
    }
    true
}

fn placement_geometry(
    kind: &MaskGeometry,
    image: Rect,
    start: Pos2,
    end: Pos2,
) -> Option<MaskGeometry> {
    let bounds = Rect::from_two_pos(start, end);
    match kind {
        MaskGeometry::Linear { .. } => Some(MaskGeometry::Linear {
            // Stored geometry rises from zero to full coverage. The gesture
            // starts at full coverage and drags toward the zero edge.
            start: img_uv(image, end),
            end: img_uv(image, start),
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

#[test]
fn linear_drag_starts_on_matte_and_fades_toward_release() {
    use egui::{pos2, vec2, Event, PointerButton};
    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.start_geometry_mask(default_linear_geometry());
    let image = Rect::from_min_size(pos2(40., 40.), vec2(120., 100.));
    let area = Rect::from_min_max(pos2(4., 20.), pos2(148., 155.));
    let mut h = egui_kittest::Harness::new_ui_state(
        move |ui, app| {
            interact(app, ui, image, area);
        },
        app,
    );
    let start = pos2(25., 90.);
    let end = pos2(130., 90.);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(Event::PointerMoved(start));
    h.step();
    h.event(button(start, true));
    h.step();
    h.event(Event::PointerMoved(end));
    h.step();
    assert!(h.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect == image)
            && shape.clip_rect.max.x == area.max.x
    }));
    assert!(h.state().develop.working().masks.is_empty());
    h.event(button(end, false));
    h.step();
    let working = h.state().develop.working();
    let [mask] = working.masks.as_slice() else {
        panic!("expected exactly one placed mask");
    };
    assert_eq!(
        mask.components[0].geometry,
        MaskGeometry::Linear {
            start: [0.75, 0.5],
            end: [-0.125, 0.5],
        }
    );
    let coverage = rpe_core::coverage_for_edit(mask, 120, 100, (120, 100), working);
    assert!(coverage[0] > 0.5);
    assert_eq!(coverage[100], 0.);
}

#[test]
fn choosing_brush_creates_no_mask_until_first_stroke() {
    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry());
    app.start_geometry_mask(empty_brush_geometry());
    assert_eq!(app.develop.working().masks.len(), 1);
    assert_eq!(app.mask_edit().unwrap().active, None);
    let image = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 100.));
    app.brush_begin(image, image.center());
    let masks = &app.develop.working().masks;
    assert_eq!(masks.len(), 2);
    assert!(
        matches!(&masks[1].components[0].geometry, MaskGeometry::Brush { strokes } if strokes.len() == 1)
    );
}
