//! State-transition tests for [`PreviewState`] and its filmstrip chrome (#395).
//!
//! No egui context or GPU is needed for any of this. The parts of
//! `PreviewState` that genuinely do need one — the two `LivePreview` render
//! lanes, and `clip_split`'s buffer lookup once a real background render has
//! landed — are covered by the existing `main_smoke.rs` `egui_kittest` tests:
//! the filmstrip resize/clamp and fullscreen tests, and
//! `sticky_clip_overlay_still_resolves_in_develop_fullscreen`.

use super::*;

const H: f32 = 120.0;

#[test]
fn new_seeds_the_filmstrip_height_and_nothing_else() {
    let state = PreviewState::new(H);
    assert_eq!(state.filmstrip().height(), H);
    assert!(!state.filmstrip().fullscreen());
    assert_eq!(state.filmstrip().scrolled(), None);
    assert_eq!(state.clip().visible(), (false, false));
    assert!(!state.sharpen_mask_view());
}

#[test]
fn fullscreen_toggles_and_leaves_the_filmstrip_height_intact() {
    // #323's behavior: entering fullscreen skips the panel entirely, so the
    // height must survive the round trip rather than resetting.
    let mut state = PreviewState::new(H);
    state.filmstrip_mut().set_height(240.0);
    state.filmstrip_mut().toggle_fullscreen();
    assert!(state.filmstrip().fullscreen());
    assert_eq!(state.filmstrip().height(), 240.0);
    state.filmstrip_mut().toggle_fullscreen();
    assert!(!state.filmstrip().fullscreen());
    assert_eq!(
        state.filmstrip().height(),
        240.0,
        "leaving fullscreen restores the last chosen height"
    );
}

#[test]
fn scroll_anchor_records_the_photo_it_last_scrolled_to() {
    let mut state = PreviewState::new(H);
    assert_eq!(state.filmstrip().scrolled(), None);
    let id = 7 as rpe_catalog::AssetId;
    state.filmstrip_mut().set_scrolled(Some(id));
    assert_eq!(state.filmstrip().scrolled(), Some(id));
    state.filmstrip_mut().set_scrolled(None);
    assert_eq!(state.filmstrip().scrolled(), None);
}

#[test]
fn wheel_points_accumulate_and_reset() {
    let mut state = PreviewState::new(H);
    *state.filmstrip_mut().wheel_points_mut() -= 12.0;
    *state.filmstrip_mut().wheel_points_mut() -= 8.0;
    assert_eq!(*state.filmstrip_mut().wheel_points_mut(), -20.0);
    state.filmstrip_mut().reset_wheel_points();
    assert_eq!(*state.filmstrip_mut().wheel_points_mut(), 0.0);
}

#[test]
fn sharpen_mask_view_is_a_plain_per_frame_flag() {
    let mut state = PreviewState::new(H);
    state.set_sharpen_mask_view(true);
    assert!(state.sharpen_mask_view());
    state.set_sharpen_mask_view(false);
    assert!(!state.sharpen_mask_view());
}

#[test]
fn before_after_mutations_go_through_the_accessor() {
    let mut state = PreviewState::new(H);
    assert_eq!(state.before_after().wipe, 0.5);
    state.before_after_mut().toggled_before = true;
    assert!(state.before_after().toggled_before);
}

#[test]
fn clip_split_reports_no_buffer_before_any_render_has_landed() {
    // The fallback embedded-JPEG texture has no matching RGBA buffer, so the
    // overlay is skipped for the frame. This is the check that replaced the
    // old call site's "clone the buffer or don't" branch — and it hands back
    // the overlay state mutably at the same time, which is the disjoint split
    // that let the ~7 MB clone go away.
    let mut state = PreviewState::new(H);
    let (source, clip) = state.clip_split(
        1 as rpe_catalog::AssetId,
        1 as rpe_catalog::DevelopVersionId,
        std::path::Path::new("nonexistent.raw"),
    );
    assert!(
        source.is_none(),
        "nothing rendered yet, nothing to classify"
    );
    assert!(!clip.any_visible());
}
