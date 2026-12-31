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
