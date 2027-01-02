use super::color_wheel::color_wheel;
use eframe::egui;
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
