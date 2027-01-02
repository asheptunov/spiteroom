use super::*;
use crate::smoke_helpers::{app_with_photos, brush_strokes};
use egui::{pos2, vec2, Event, PointerButton};
use egui_kittest::Harness;

fn stroke(h: &mut Harness<'_, RpeApp>) {
    let from = pos2(40., 100.);
    let to = pos2(140., 100.);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    for event in [
        Event::PointerMoved(from),
        press(from, true),
        Event::PointerMoved(to),
        press(to, false),
    ] {
        h.event(event);
        h.step();
    }
}

#[test]
fn deleting_the_final_mask_disarms_implicit_brush_creation() {
    let (mut app, _) = app_with_photos(1);
    app.enter_mask_mode();
    let rect = egui::Rect::from_min_size(pos2(0., 0.), vec2(200., 200.));
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect, None);
            app.record_history(&ctx);
        },
        app,
    );

    stroke(&mut h);
    assert_eq!(brush_strokes(h.state(), 0).len(), 1);
    let original = h.state().develop.working().masks[0].clone();
    h.state_mut().delete_active_mask();
    h.step();
    stroke(&mut h);
    assert!(h.state().develop.working().masks.is_empty());
    assert_eq!(h.state().tool_mode(), DevelopToolMode::Mask);

    h.state_mut().undo();
    h.step();
    assert_eq!(h.state().develop.working().masks, [original]);
    h.state_mut().redo();
    h.step();
    stroke(&mut h);
    assert!(h.state().develop.working().masks.is_empty());

    h.state_mut().add_brush_mask();
    h.step();
    stroke(&mut h);
    assert_eq!(brush_strokes(h.state(), 0).len(), 1);
}

#[test]
fn gallery_linear_grip_hover_and_press_share_a_wider_resize_target() {
    use egui::{pos2, vec2, CursorIcon, Event, PointerButton};
    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry());
    let rect = egui::Rect::from_min_size(pos2(0., 0.), vec2(200., 200.));
    let mut h = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            crate::v2::enable(&ctx, true);
            app.mask_interact_and_paint(ui, &ctx, rect, rect, None);
            app.record_history(&ctx);
        },
        app,
    );
    let end = pos2(100., 130.);
    let highlighted = |h: &egui_kittest::Harness<'_, RpeApp>| {
        h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Circle(circle)
                if circle.center.distance(end) < 0.1 && (circle.radius - 10.).abs() < 0.1)
        })
    };
    let measure = |h: &egui_kittest::Harness<'_, RpeApp>| match h.state().develop.working().masks[0]
        .components[0]
        .geometry
    {
        MaskGeometry::Linear { start, end } => (start, end),
        _ => panic!("expected a linear gradient"),
    };
    let rotate = pos2(120., 145.);
    h.event(Event::PointerMoved(rotate));
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::None);
    assert!(!highlighted(&h));

    // This point was inside the painted square highlight but outside the old
    // circular hit area, so clicking it used to rotate the whole gradient.
    let grab = pos2(111., 141.);
    h.event(Event::PointerMoved(grab));
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Grab);
    assert!(highlighted(&h));
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let original = measure(&h);
    h.event(press(grab, true));
    h.step();
    assert_eq!(measure(&h), original, "press must not jump to the pointer");
    assert!(matches!(
        h.state().mask_edit().unwrap().handle_drag,
        Some(MaskHandle::LinearEnd)
    ));
    let farther = grab + vec2(0., 25.);
    h.event(Event::PointerMoved(farther));
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Grabbing);
    let (start, end) = measure(&h);
    assert!((start[1] - 0.225).abs() < 1e-5 && (end[1] - 0.775).abs() < 1e-5);
    assert_eq!((start[0], end[0]), (0.5, 0.5));
    h.event(press(farther, false));
    h.step();
    assert!(h.state().mask_edit().unwrap().handle_drag.is_none());
    h.state_mut().undo();
    assert_eq!(measure(&h), original);

    h.event(Event::PointerMoved(rotate));
    h.step();
    h.event(press(rotate, true));
    h.step();
    assert_eq!(measure(&h), original, "rotation starts without a jump");
    assert!(matches!(
        h.state().mask_edit().unwrap().handle_drag,
        Some(MaskHandle::LinearRotate)
    ));
    let turned = pos2(150., 110.);
    h.event(Event::PointerMoved(turned));
    h.step();
    h.event(press(turned, false));
    h.step();
    let (start, end) = measure(&h);
    assert!((start[0] + end[0] - 1.).abs() < 1e-5);
    assert!((start[1] + end[1] - 1.).abs() < 1e-5);
    assert!((pos2(start[0], start[1]).distance(pos2(end[0], end[1])) - 0.3).abs() < 1e-5);
    assert!((start[0] - end[0]).abs() > 0.1, "axis rotated");
    h.state_mut().undo();
    assert_eq!(measure(&h), original);
}
