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

/// A single most-recent cull confirmation. Only one is ever shown: a second
/// keystroke replaces the first outright rather than stacking, so a fast cull
/// pass shows the latest value instead of a queue of stale ones.
#[derive(Default)]
pub struct CullToast {
    /// The message and the instant it stops being visible. `None` before the
    /// first keystroke, and after the caller observes an expired toast.
    shown: Option<(String, Instant)>,
}

impl CullToast {
    /// Show `message`, replacing any toast already up, for [`TOAST_DWELL`]
    /// starting at `now`.
    pub fn show(&mut self, message: impl Into<String>, now: Instant) {
        self.shown = Some((message.into(), now + TOAST_DWELL));
    }

    /// The message to paint at `now`, or `None` once it has expired.
    pub fn visible_at(&self, now: Instant) -> Option<&str> {
        self.shown
            .as_ref()
            .filter(|(_, expires_at)| now < *expires_at)
            .map(|(message, _)| message.as_str())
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

/// The toast text for a settled star rating. Stars read faster than a numeral
/// at a glance, with the count spelled out for unambiguity; 0 has no stars to
/// draw, so it gets prose.
pub fn rating_message(stars: u8) -> String {
    if stars == 0 {
        "No rating".into()
    } else {
        format!("{} ({stars})", "★".repeat(stars as usize))
    }
}

/// The toast text for a settled color label.
pub fn label_message(label: ColorLabel) -> String {
    match label {
        ColorLabel::None => "No label".into(),
        // Capitalized for display; `as_str` is the lowercase config spelling.
        other => {
            let name = other.as_str();
            let mut text = String::new();
            text.push_str(&name[..1].to_uppercase());
            text.push_str(&name[1..]);
            text
        }
    }
}

#[cfg(test)]
#[path = "cull_toast_tests.rs"]
mod tests;
