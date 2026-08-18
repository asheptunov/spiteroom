//! Pure state-transition tests for [`ClipOverlayState`] (#395).
//!
//! Everything here runs without egui or a GPU: the type's whole point is that
//! the *decision* of which ends show is separable from the rasterization that
//! needs a render context. `ClipOverlayState::draw` — the texture build and
//! paint — is the part that genuinely cannot be exercised headlessly; it is
//! covered by the existing `main_smoke.rs` tests that run the develop view
//! through `egui_kittest`, notably
//! `sticky_clip_overlay_still_resolves_in_develop_fullscreen`.

use super::*;

#[test]
fn default_state_shows_nothing() {
    let clip = ClipOverlayState::default();
    assert_eq!(clip.visible(), (false, false));
    assert!(!clip.any_visible());
    assert!(!clip.sticky_high());
    assert!(!clip.sticky_low());
}

#[test]
fn triangle_click_flips_exactly_one_end() {
    let mut clip = ClipOverlayState::default();
    clip.toggle_sticky_high();
    assert!(clip.sticky_high() && !clip.sticky_low());
    clip.toggle_sticky_low();
    assert!(clip.sticky_high() && clip.sticky_low());
    clip.toggle_sticky_high();
    assert!(!clip.sticky_high() && clip.sticky_low());
}

#[test]
fn toggle_both_turns_everything_off_when_either_end_is_on() {
    // The hotkey computes `!(high || low)` rather than flipping each bit, so
    // the mixed state collapses to off, not to the inverse pair.
    let mut clip = ClipOverlayState::default();
    clip.toggle_sticky_high();
    clip.toggle_sticky_both();
    assert!(!clip.sticky_high() && !clip.sticky_low());
    clip.toggle_sticky_both();
    assert!(
        clip.sticky_high() && clip.sticky_low(),
        "both off -> both on"
    );
}

#[test]
fn resolve_stores_and_returns_the_same_pair() {
    let mut clip = ClipOverlayState::default();
    clip.set_alt(true, false);
    assert_eq!(clip.resolve(false), (true, false));
    assert_eq!(
        clip.visible(),
        (true, false),
        "stored for the painter to read"
    );
    assert!(clip.any_visible());
}

#[test]
fn hold_shows_both_ends_without_touching_sticky() {
    let mut clip = ClipOverlayState::default();
    assert_eq!(clip.resolve(true), (true, true));
    assert!(
        !clip.sticky_high() && !clip.sticky_low(),
        "hold is transient; it must not become sticky"
    );
    assert_eq!(clip.resolve(false), (false, false), "released -> gone");
}

#[test]
fn sticky_survives_a_frame_but_alt_does_not_once_cleared() {
    // The fullscreen path: the Basic tone panel is the only observer of the
    // alt drags, so a frame it does not run must treat them as released while
    // leaving the sticky state alone.
    let mut clip = ClipOverlayState::default();
    clip.toggle_sticky_high();
    clip.set_alt(false, true);
    assert_eq!(clip.resolve(false), (true, true));

    clip.clear_alt();
    assert_eq!(
        clip.resolve(false),
        (true, false),
        "sticky high stays, the alt-driven low end goes"
    );
}

#[test]
fn every_trigger_reaches_the_resolution() {
    // Exercised through the state machine rather than the free function, so a
    // future field that `resolve` forgets to read would fail here.
    let mut clip = ClipOverlayState::default();
    clip.set_alt(true, true);
    clip.toggle_sticky_both();
    assert_eq!(clip.resolve(true), (true, true));
    clip.set_alt(false, false);
    clip.toggle_sticky_both();
    assert_eq!(clip.resolve(false), (false, false));
}
