//! Two-finger touchpad motion on Windows (#768). `rpe_touchpad` reports it
//! without the axis lock that wheel messages have, and it goes to egui as the
//! same events a macOS trackpad produces, for `scroll_gesture` to act on.

use egui::{Context, Event, Id, Modifiers, MouseWheelUnit, RawInput, TouchPhase, ViewportId};
use rpe_touchpad::{Phase, Touchpad};

/// Where the pointer is, as far as the photo knows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pointer {
    /// The photo is still loading, as just after a change of photo.
    Unknown,
    /// Over a panel, a dialog or another screen.
    Elsewhere,
    /// Over the photo, which plain scrolling `moves` or not.
    OverPhoto { moves: bool },
}

fn pointer_id() -> Id {
    Id::new("touchpad pointer")
}

fn note(ctx: &Context, pointer: Pointer) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(pointer_id(), (pass, pointer)));
}

/// What was noted in `pass`. Nothing is noted where no photo is on show.
fn noted(ctx: &Context, pass: u64) -> Pointer {
    match ctx.data(|d| d.get_temp::<(u64, Pointer)>(pointer_id())) {
        Some((at, pointer)) if at == pass => pointer,
        _ => Pointer::Elsewhere,
    }
}

/// A photo is on show, drawn or not. Comes before [`drawn`] in a pass.
pub(super) fn on_show(ctx: &Context) {
    note(ctx, Pointer::Unknown);
}

/// The photo was drawn, with the pointer over it or not.
pub(super) fn drawn(ctx: &Context, over: bool, moves: bool) {
    let pointer = if over {
        Pointer::OverPhoto { moves }
    } else {
        Pointer::Elsewhere
    };
    note(ctx, pointer);
}

#[derive(Default)]
pub(crate) enum Feed {
    #[default]
    NotStarted,
    On(Touchpad),
    /// Touchpad gestures arrive as wheel messages.
    Off,
}

impl Feed {
    /// Add what the fingers did since the last frame.
    pub(crate) fn input(&mut self, ctx: &Context, raw: &mut RawInput) {
        let Self::On(touchpad) = self else { return };
        if raw.viewport_id != ViewportId::ROOT {
            return;
        }
        match touchpad.update() {
            Ok(events) => {
                let (scale, modifiers) = (ctx.pixels_per_point(), raw.modifiers);
                let events = events.into_iter().map(|e| event(e, scale, modifiers));
                raw.events.extend(events);
            }
            Err(error) => self.fall_back(&error),
        }
    }

    /// Decide what the next contact does, once this frame's photo is placed.
    pub(crate) fn finish(&mut self, ctx: &Context, frame: &eframe::Frame) {
        if matches!(self, Self::NotStarted) {
            let wake = ctx.clone();
            match Touchpad::new(frame, move || wake.request_repaint()) {
                Ok(touchpad) => *self = Self::On(touchpad),
                Err(error) => self.fall_back(&error),
            }
        }
        let Self::On(touchpad) = self else { return };
        let pointer = noted(ctx, ctx.cumulative_pass_nr());
        touchpad.want(pointer == Pointer::OverPhoto { moves: true });
        if touchpad.is_live() {
            // The pointer left the photo, or something opened over it.
            if pointer == Pointer::Elsewhere {
                touchpad.cancel();
            }
            ctx.request_repaint();
        }
    }

    fn fall_back(&mut self, error: &dyn std::fmt::Display) {
        crate::logging::log_line(format!("touchpad panning uses wheel messages: {error}"));
        *self = Self::Off;
    }
}

fn event(event: rpe_touchpad::Event, pixels_per_point: f32, modifiers: Modifiers) -> Event {
    match event {
        rpe_touchpad::Event::Pan { delta, phase } => Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: egui::Vec2::from(delta) / pixels_per_point,
            phase: match phase {
                Phase::Start => TouchPhase::Start,
                Phase::Move => TouchPhase::Move,
                Phase::End => TouchPhase::End,
            },
            modifiers,
        },
        rpe_touchpad::Event::Zoom(factor) => Event::Zoom(factor),
    }
}

#[cfg(test)]
#[path = "touchpad_tests.rs"]
mod tests;
