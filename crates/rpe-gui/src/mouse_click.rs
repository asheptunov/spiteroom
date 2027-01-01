//! Small mouse movement tolerance for explicitly opted-in click-only controls.
use egui::{Event, Pos2, Response};

const TRAVEL: f32 = 10.;

/// Ordinary button with opt-in mouse travel tolerance.
pub(crate) fn button(ui: &mut egui::Ui, label: impl Into<egui::WidgetText>) -> bool {
    clicked(&ui.button(label))
}

/// Standard egui checkbox with opt-in mouse travel tolerance.
pub(crate) fn checkbox(ui: &mut egui::Ui, checked: &mut bool, label: egui::WidgetText) -> Response {
    let mut response = ui.checkbox(checked, label.clone());
    if recover(&response) {
        *checked = !*checked;
        response.mark_changed();
        ui.ctx().request_repaint();
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                response.enabled(),
                *checked,
                label.text(),
            )
        });
    }
    response
}

/// Menu anchored to an opted-in click-only button.
pub(crate) fn menu(response: &Response) -> egui::Popup<'_> {
    egui::Popup::menu(response)
        .open_memory(clicked(response).then_some(egui::SetOpenCommand::Toggle))
}

pub(crate) fn clicked(response: &Response) -> bool {
    recover(response) || response.clicked()
}

/// Return only a recovered primary mouse click. Callers that distinguish
/// keyboard activation can keep their existing handling for native clicks.
pub(crate) fn recover(response: &Response) -> bool {
    let ctx = &response.ctx;
    let key = response.id.with("small mouse click");
    let mut start = ctx.data_mut(|data| data.remove_temp::<(Pos2, f64, u64)>(key));
    // A scroll area or another drag target can capture the same press.
    // Keep its gesture instead of also activating the button on release.
    if !response.enabled() || ctx.dragged_id().is_some() || ctx.drag_stopped_id().is_some() {
        return false;
    }
    let frame = ctx.cumulative_frame_nr();
    let max_duration = ctx.options(|o| o.input_options.max_click_duration);
    let (start, released) = ctx.input(|input| {
        let pointer = &input.pointer;
        if pointer.primary_pressed() {
            start = pointer
                .press_origin()
                .filter(|p| {
                    response.is_pointer_button_down_on() && response.interact_rect.contains(*p)
                })
                .map(|p| (p, input.time, frame));
        }
        let released = pointer.primary_released();
        let valid = start.filter(|(origin, began, last)| {
            let near = |p: Pos2| p.distance(*origin) <= TRAVEL;
            input.focused
                && !input.any_touches()
                && frame.saturating_sub(*last) <= 1
                && input.time - began <= max_duration
                && pointer.interact_pos().is_some_and(near)
                && input.events.iter().all(|event| match event {
                    Event::PointerMoved(p) => near(*p),
                    Event::PointerGone | Event::Touch { .. } | Event::MouseWheel { .. } => false,
                    _ => true,
                })
        });
        let keep = valid.filter(|_| pointer.primary_down() && !released);
        (keep, released && valid.is_some())
    });
    if let Some((origin, began, _)) = start {
        ctx.data_mut(|data| data.insert_temp(key, (origin, began, frame)));
    }
    released && response.contains_pointer() && !response.clicked()
}

#[test]
fn slight_motion_clicks_only_inside_text_and_icon_buttons() {
    use egui::{pos2, vec2, Event, PointerButton};
    use egui_kittest::{kittest::Queryable, Harness};
    for icon_button in [false, true] {
        let mut h = Harness::new_ui_state(
            |ui, count: &mut usize| {
                crate::v2::enable(ui.ctx(), true);
                let response = if icon_button {
                    crate::v2::icon(ui, "Sample action", "close")
                } else {
                    ui.button("Sample action")
                };
                if clicked(&response) {
                    *count += 1;
                }
            },
            0,
        );
        let rect = h.get_by_label("Sample action").rect();
        let center = rect.center();
        let farther = |v| center + vec2(v, 0.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let click_path = |h: &mut Harness<'_, usize>, press, release| {
            h.event(Event::PointerMoved(press));
            h.step();
            h.event(button(press, true));
            h.step();
            h.event(Event::PointerMoved(release));
            h.step();
            h.event(button(release, false));
            h.step();
        };
        assert!(rect.contains(farther(8.)));
        click_path(&mut h, center, farther(8.));
        assert_eq!(*h.state(), 1);
        click_path(
            &mut h,
            pos2(rect.max.x - 2., center.y),
            pos2(rect.max.x + 6., center.y),
        );
        assert_eq!(*h.state(), 1);
        click_path(&mut h, center, center);
        assert_eq!(*h.state(), 2);
        // A deliberate move and return in the same frame must not click.
        h.event(button(center, true));
        h.step();
        h.event(Event::PointerMoved(farther(18.)));
        h.event(Event::PointerMoved(center));
        h.event(button(center, false));
        h.step();
        assert_eq!(*h.state(), 2);
        let touch = |phase, pos| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: None,
        };
        h.event(touch(egui::TouchPhase::Start, center));
        h.event(button(center, true));
        h.step();
        h.event(touch(egui::TouchPhase::Move, farther(8.)));
        h.event(Event::PointerMoved(farther(8.)));
        h.step();
        h.event(touch(egui::TouchPhase::End, farther(8.)));
        h.event(button(farther(8.), false));
        h.step();
        assert_eq!(*h.state(), 2);
    }
}

#[test]
fn scrolling_during_small_pointer_motion_does_not_recover_a_click() {
    use egui::{vec2, Modifiers, MouseWheelUnit, PointerButton, TouchPhase};
    use egui_kittest::{kittest::Queryable, Harness};
    let mut h = Harness::new_ui_state(
        |ui, count| {
            if button(ui, "Sample action") {
                *count += 1;
            }
        },
        0,
    );
    let center = h.get_by_label("Sample action").rect().center();
    let end = center + vec2(8., 0.);
    let primary = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(center));
    h.step();
    h.event(primary(center, true));
    h.step();
    h.event(Event::PointerMoved(end));
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0., 12.),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.step();
    h.event(primary(end, false));
    h.step();
    assert_eq!(*h.state(), 0);
}

#[cfg(test)]
#[path = "mouse_click_controls_tests.rs"]
mod controls_tests;
