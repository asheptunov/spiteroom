//! Two-finger touchpad motion on Windows (#768). `rpe_touchpad` reports it
//! without the axis lock that wheel messages have, and it goes to egui as the
//! same events a macOS trackpad produces, for `scroll_gesture` to act on.

use egui::{Context, Event, Id, Modifiers, MouseWheelUnit, RawInput, TouchPhase, ViewportId};
use rpe_touchpad::{Phase, Touchpad};

/// Left by the photo under the pointer, if there is one this pass.
#[derive(Clone, Copy)]
struct Hovered {
    pass: u64,
    moves: bool,
}

fn hovered_id() -> Id {
    Id::new("photo under the touchpad pointer")
}

/// The pointer is over the photo, and plain scrolling `moves` it or not.
pub(super) fn over_photo(ctx: &Context, moves: bool) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(hovered_id(), Hovered { pass, moves }));
}

/// What [`over_photo`] said this pass.
fn hovered(ctx: &Context) -> Option<bool> {
    ctx.data(|d| d.get_temp::<Hovered>(hovered_id()))
        .filter(|hovered| hovered.pass == ctx.cumulative_pass_nr())
        .map(|hovered| hovered.moves)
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
        let photo = hovered(ctx);
        touchpad.want(photo == Some(true));
        if touchpad.is_live() {
            // The pointer left the photo, or something opened over it.
            if photo.is_none() {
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
