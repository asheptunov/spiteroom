//! What a run of Direct Manipulation updates means, free of any system call.
//!
//! Direct Manipulation moves an imaginary sheet: it reports where the sheet is
//! and how large, and whether fingers, momentum or nothing is moving it.

/// Where a pan has got to. Momentum is a pan of its own, straight after the
/// fingers' pan ends, as on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Move,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// The content moved this far, in physical pixels: right and down.
    Pan { delta: [f32; 2], phase: Phase },
    /// The content grew by this factor about the pointer.
    Zoom(f32),
}

/// What moves the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Fingers,
    Momentum,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub scale: f32,
    pub offset: [f32; 2],
}

impl Sheet {
    pub const HOME: Self = Self {
        scale: 1.0,
        offset: [0.0; 2],
    };
}

/// A scale this close to the last one is rounding.
const SAME_SCALE: f32 = 1e-5;

#[derive(Clone, Copy, Default, PartialEq)]
enum Doing {
    #[default]
    Nothing,
    Panning,
    Coasting,
    /// A pinch also drags the sheet about, so its motion is not a pan.
    Pinching,
}

pub(crate) struct Gesture {
    status: Status,
    doing: Doing,
    sheet: Sheet,
    /// Cancelled: silent until the next contact is taken over.
    muted: bool,
    events: Vec<Event>,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            status: Status::Nothing,
            doing: Doing::Nothing,
            sheet: Sheet::HOME,
            muted: false,
            events: Vec::new(),
        }
    }
}

impl Gesture {
    /// A contact was taken over.
    pub fn contact(&mut self) {
        self.muted = false;
    }

    pub fn cancel(&mut self) {
        self.stop();
        self.muted = true;
    }

    /// Whether the sheet may still move, or did and nobody has asked yet.
    pub fn is_live(&self) -> bool {
        self.status != Status::Nothing || !self.events.is_empty()
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Returns true when the sheet must go back home for the next gesture.
    pub fn status(&mut self, status: Status) -> bool {
        let before = std::mem::replace(&mut self.status, status);
        if before == status {
            return false;
        }
        match status {
            Status::Momentum if self.doing == Doing::Panning => {
                self.stop();
                self.doing = Doing::Coasting;
                self.pan([0.0; 2], Phase::Start);
                false
            }
            // Momentum after a pinch is the rest of the pinch.
            Status::Momentum => false,
            // New fingers catch a coasting sheet where it is.
            Status::Fingers => {
                self.stop();
                false
            }
            Status::Nothing => {
                self.stop();
                std::mem::replace(&mut self.sheet, Sheet::HOME) != Sheet::HOME
            }
        }
    }

    pub fn moved(&mut self, sheet: Sheet) {
        // Never seen in practice, but no size can be compared with it.
        if !(sheet.scale.is_finite() && sheet.scale > 0.0) {
            return;
        }
        let last = std::mem::replace(&mut self.sheet, sheet);
        if self.status == Status::Nothing || self.muted {
            return;
        }
        let factor = sheet.scale / last.scale;
        if (factor - 1.0).abs() > SAME_SCALE {
            if self.doing != Doing::Pinching {
                self.stop();
                self.doing = Doing::Pinching;
            }
            self.events.push(Event::Zoom(factor));
            return;
        }
        let delta = [
            sheet.offset[0] - last.offset[0],
            sheet.offset[1] - last.offset[1],
        ];
        if self.doing == Doing::Pinching || delta == [0.0; 2] {
            return;
        }
        let phase = if self.doing == Doing::Nothing {
            self.doing = Doing::Panning;
            Phase::Start
        } else {
            Phase::Move
        };
        self.pan(delta, phase);
    }

    fn stop(&mut self) {
        if matches!(self.doing, Doing::Panning | Doing::Coasting) {
            self.pan([0.0; 2], Phase::End);
        }
        self.doing = Doing::Nothing;
    }

    fn pan(&mut self, delta: [f32; 2], phase: Phase) {
        self.events.push(Event::Pan { delta, phase });
    }
}

/// Whether to take over a contact that has just begun.
pub(crate) fn takes(touchpad: bool, wanted: bool, modifier_held: bool) -> bool {
    touchpad && wanted && !modifier_held
}

#[cfg(test)]
#[path = "gesture_tests.rs"]
mod tests;
