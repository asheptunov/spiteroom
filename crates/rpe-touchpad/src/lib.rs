//! Two-finger gestures from a Windows precision touchpad (#768).
//!
//! Windows turns touchpad panning into wheel messages, and locks each gesture
//! to one axis before it does. Direct Manipulation reports the fingers' own
//! motion instead, and locks to an axis only when asked to. A [`Touchpad`]
//! takes over the contacts its window wants and leaves every other one to
//! arrive as wheel messages, as before.
//!
//! Other platforms report both axes already, so there this crate is empty.

#[cfg(any(windows, test))]
mod gesture;
#[cfg(windows)]
mod viewport;
#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use gesture::{Event, Phase};
#[cfg(windows)]
pub use window::Touchpad;
