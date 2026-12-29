//! A run of keyboard or screen reader changes to one slider is one undo step and
//! one History entry (#600). The value shows at once and is saved when the run
//! ends: after a short pause, or before anything else is allowed to happen.

use super::*;
use egui::{accesskit, Context, Event, Id, Key};

/// Seconds after the last key release that still belong to the same run.
const PAUSE: f64 = 0.6;

#[derive(Clone, Copy)]
pub(crate) struct Run {
    slider: Id,
    focus: Option<Id>,
    last: f64,
}

fn mark() -> Id {
    Id::new("slider changed by key")
}

fn pointer_mark() -> Id {
    mark().with("pointer")
}

/// Both editors report changes here. A pause on the rail should reveal
/// fine detail even before the button comes up, independently of Undo.
pub(crate) fn dragging(ctx: &Context) -> bool {
    let Some(last) = ctx.data(|d| d.get_temp::<f64>(pointer_mark())) else {
        return false;
    };
    let (down, now) = ctx.input(|i| (i.pointer.primary_down(), i.time));
    let left = 0.100 - (now - last);
    if down && left > 0. {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        return true;
    }
    false
}

/// A slider calls this when its value changed. Pointer gestures are left to
/// the pointer's own rule: one step on release.
pub(crate) fn changed(ctx: &Context, slider: Id) {
    if let Some(time) = ctx.input(|i| i.pointer.primary_down().then_some(i.time)) {
        ctx.data_mut(|d| d.insert_temp(pointer_mark(), time));
        // The New UI paints the photo before it visits the slider.
        ctx.request_repaint();
        return;
    }
    let keyed = ctx.input(|i| {
        !i.pointer.any_down()
            && !i.pointer.any_released()
            && i.events.iter().any(|e| {
                matches!(
                    e,
                    Event::Key { .. } | Event::Text(_) | Event::AccessKitActionRequest(_)
                )
            })
    });
    if keyed {
        ctx.data_mut(|d| d.insert_temp(mark(), slider));
    }
}

/// Whether `event` is anything other than more of the same adjustment.
fn interrupts(event: &Event, run: Run, typing: bool) -> bool {
    match event {
        Event::PointerButton { pressed, .. } => *pressed,
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            let arrow = matches!(
                key,
                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
            );
            // Typing a number in the field beside the slider.
            let typed = typing && !matches!(key, Key::Enter | Key::Tab | Key::Escape);
            modifiers.command || modifiers.alt || !(arrow || typed)
        }
        Event::AccessKitActionRequest(request) => {
            request.target_node != run.slider.accesskit_id()
                || !matches!(
                    request.action,
                    accesskit::Action::Increment
                        | accesskit::Action::Decrement
                        | accesskit::Action::SetValue
                )
        }
        Event::Copy | Event::Cut | Event::Paste(_) | Event::WindowFocused(false) => true,
        _ => false,
    }
}

/// Before this frame's input reaches anything: save the pending value if the
/// input is about something else, so that no action can overtake or lose it.
pub(crate) fn begin_frame(app: &mut RpeApp, ctx: &Context) {
    if ctx.input(|i| i.pointer.primary_pressed() || i.pointer.primary_released()) {
        ctx.data_mut(|d| d.remove::<f64>(pointer_mark()));
    }
    if ctx.input(|i| i.viewport().close_requested()) {
        app.commit_edit();
        return;
    }
    let Some(run) = app.develop.history.run else {
        return;
    };
    let typing = ctx.text_edit_focused();
    if app.session.module() != Module::Develop
        || ctx.input(|i| i.events.iter().any(|e| interrupts(e, run, typing)))
    {
        app.commit_edit();
    }
}

/// After the sliders: start or extend the run, or let it end. The caller saves
/// once there is no run left.
pub(crate) fn observe(app: &mut RpeApp, ctx: &Context) {
    let slider = ctx.data_mut(|d| {
        let slider = d.get_temp::<Id>(mark());
        d.remove::<Id>(mark());
        slider
    });
    let focus = ctx.memory(|m| m.focused());
    let (now, busy) = ctx.input(|i| {
        let released = i
            .events
            .iter()
            .any(|e| matches!(e, Event::Key { pressed: false, .. }));
        let held = [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ]
        .iter()
        .any(|&key| i.key_down(key));
        (i.time, released || held)
    });
    let run = &mut app.develop.history.run;
    if let Some(slider) = slider {
        *run = Some(Run {
            slider,
            focus,
            last: now,
        });
    }
    let Some(current) = run else {
        return;
    };
    if busy {
        current.last = now;
    }
    let left = PAUSE - (now - current.last);
    if current.focus != focus || left <= 0. {
        *run = None;
    } else {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
}
