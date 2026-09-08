//! The transient cull-feedback toast: the short "★★★" / "Red" notice shown
//! under the image when a rating or color-label keystroke lands (#411).
//!
//! Lightroom shows the same confirmation, and it earns its place when the
//! filmstrip is hidden — during fullscreen culling there is otherwise nothing
//! on screen that reflects the keystroke.
//!
//! Time is a parameter, never read from the clock in here. The caller passes
//! the frame's `Instant`, so the visibility rule is a pure function that tests
//! can exercise at chosen instants instead of sleeping through a real 1.5 s.

use std::time::{Duration, Instant};

use rpe_catalog::ColorLabel;

/// How long a toast stays up. Roughly Lightroom's dwell — long enough to read
/// during a cull pass, short enough not to sit over the image.
pub const TOAST_DWELL: Duration = Duration::from_millis(1500);

/// What one confirmation draws: a glyph line the eye reads at a glance, and the
/// same value spelled out underneath it.
///
/// A rating's glyph is its stars, so `glyph` carries the text. A color label has
/// no glyph character — it draws a swatch in the label's own color instead, so
/// `swatch` is set and `glyph` is empty. Exactly one of the two is populated.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ToastMessage {
    /// The large top line (e.g. `"★★★"`). Empty when `swatch` supplies the mark.
    pub glyph: String,
    /// A color square to paint as the top line, for labels.
    pub swatch: Option<ColorLabel>,
    /// The small line underneath, naming the value (`"3 stars"`, `"Red"`).
    pub text: String,
}

/// A single most-recent cull confirmation. Only one is ever shown: a second
/// keystroke replaces the first outright rather than stacking, so a fast cull
/// pass shows the latest value instead of a queue of stale ones.
#[derive(Default)]
pub struct CullToast {
    /// The message and the instant it stops being visible. `None` before the
    /// first keystroke, and after the caller observes an expired toast.
    shown: Option<(ToastMessage, Instant)>,
}

impl CullToast {
    /// Show `message`, replacing any toast already up, for [`TOAST_DWELL`]
    /// starting at `now`.
    pub fn show(&mut self, message: ToastMessage, now: Instant) {
        self.shown = Some((message, now + TOAST_DWELL));
    }

    /// The message to paint at `now`, or `None` once it has expired.
    pub fn visible_at(&self, now: Instant) -> Option<&ToastMessage> {
        self.shown
            .as_ref()
            .filter(|(_, expires_at)| now < *expires_at)
            .map(|(message, _)| message)
    }

    /// How much longer the toast is visible, for the caller's repaint request —
    /// without it the toast would linger until some other input woke a frame.
    pub fn remaining_at(&self, now: Instant) -> Option<Duration> {
        self.shown
            .as_ref()
            .map(|(_, expires_at)| expires_at.saturating_duration_since(now))
            .filter(|remaining| !remaining.is_zero())
    }
}

/// The toast for a settled star rating: the stars themselves, with the count
/// spelled out underneath. Zero has no stars to draw, so the glyph line is
/// empty and only the prose remains.
pub fn rating_message(stars: u8) -> ToastMessage {
    ToastMessage {
        glyph: "★".repeat(stars as usize),
        swatch: None,
        text: match stars {
            0 => "No rating".into(),
            1 => "1 star".into(),
            n => format!("{n} stars"),
        },
    }
}

/// The toast for a settled color label: a square in the label's own color, with
/// the name underneath. Clearing the label has no color to show, so it draws
/// prose alone rather than an empty or gray square.
pub fn label_message(label: ColorLabel) -> ToastMessage {
    ToastMessage {
        glyph: String::new(),
        swatch: (label != ColorLabel::None).then_some(label),
        text: match label {
            ColorLabel::None => "No label".into(),
            // Capitalized for display; `as_str` is the lowercase config spelling.
            other => {
                let name = other.as_str();
                let mut text = String::new();
                text.push_str(&name[..1].to_uppercase());
                text.push_str(&name[1..]);
                text
            }
        },
    }
}

#[cfg(test)]
#[path = "cull_toast_tests.rs"]
mod tests;
