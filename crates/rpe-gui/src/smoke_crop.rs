//! Crop-canvas gesture smoke tests: the drag zones and the pan hold, driven
//! through `crop_interact_and_paint` with real pointer and key input (#417).

use super::smoke_helpers::*;
use super::*;

/// Center of the default (full-frame) crop rect, well clear of every edge
/// and corner hit band.
fn interior() -> egui::Pos2 {
    CROP_CANVAS_IMG.center()
}

/// Dragging anywhere inside the crop moves the rect — the whole interior is
/// the move gesture now, not a central nub.
#[test]
fn interior_drag_moves_the_crop_not_the_view() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    // Start from a full-frame crop shrunk enough that it has room to move.
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.4,
        angle: 0.0,
    };
    harness.run();
    let before = harness.state().crop_edit().unwrap().crop;
    let center = harness.state().preview_state.zoom().center();

    let from = interior();
    drag_pointer(&mut harness, from, from + egui::vec2(40.0, 20.0));

    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        after.x > before.x && after.y > before.y,
        "interior drag must move the crop rect: {before:?} -> {after:?}"
    );
    assert_eq!(
        (after.width, after.height),
        (before.width, before.height),
        "a move must not resize the crop"
    );
    assert_eq!(
        harness.state().preview_state.zoom().center(),
        center,
        "a move must not pan the view"
    );
}

/// A full-frame crop — the default on entering crop mode — cannot move: its
/// footprint fills the image, so the clamp pins it. The interior must fall
/// through to a view pan there rather than swallowing every drag (#417).
#[test]
fn full_frame_crop_interior_pans_instead_of_swallowing_the_drag() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let before = harness.state().crop_edit().unwrap().crop;
    assert!(before.is_full_frame(), "crop mode opens on the full frame");
    let center = harness.state().preview_state.zoom().center();

    let from = interior();
    drag_pointer(&mut harness, from, from + egui::vec2(40.0, 20.0));

    assert_eq!(
        harness.state().crop_edit().unwrap().crop,
        before,
        "a full-frame crop has no room to move"
    );
    assert_ne!(
        harness.state().preview_state.zoom().center(),
        center,
        "so the drag must pan the view instead of doing nothing"
    );
}

/// Space+drag pans the view and leaves the crop alone — the gesture that
/// replaces the interior falling through to a pan.
#[test]
fn space_drag_pans_the_view_without_changing_the_crop() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.4,
        angle: 0.0,
    };
    harness.run();
    let before = harness.state().crop_edit().unwrap().crop;
    let center = harness.state().preview_state.zoom().center();

    with_key_held(&mut harness, egui::Key::Space, |harness| {
        let from = interior();
        drag_pointer(harness, from, from + egui::vec2(40.0, 20.0));
    });

    assert_eq!(
        harness.state().crop_edit().unwrap().crop,
        before,
        "the pan hold must leave the crop rect untouched"
    );
    assert_ne!(
        harness.state().preview_state.zoom().center(),
        center,
        "Space+drag must pan the view"
    );
}

/// Space is the pan hold in crop mode, so it must not also toggle zoom
/// there — pressing it leaves fit/zoom state alone.
#[test]
fn space_does_not_toggle_zoom_in_crop_mode() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let fit = harness.state().preview_state.zoom().is_fit();

    with_key_held(&mut harness, egui::Key::Space, |_| {});

    assert_eq!(
        harness.state().preview_state.zoom().is_fit(),
        fit,
        "Space in crop mode is the pan hold, not toggle-zoom"
    );
}

/// Outside crop mode Space keeps its toggle-zoom meaning.
#[test]
fn space_still_toggles_zoom_outside_crop_mode() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    // Leave crop mode; the harness's canvas painting is a no-op without a
    // session, so only the shared key handler runs.
    harness
        .state_mut()
        .set_develop_tool_mode(DevelopToolMode::Edit);
    harness.run();
    let fit = harness.state().preview_state.zoom().is_fit();

    with_key_held(&mut harness, egui::Key::Space, |_| {});

    assert_ne!(
        harness.state().preview_state.zoom().is_fit(),
        fit,
        "Space in Develop must still toggle zoom"
    );
}
