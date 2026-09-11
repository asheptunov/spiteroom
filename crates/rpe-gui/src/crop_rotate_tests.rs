use super::*;

use crate::crop::pick_handle;

fn crop(x: f32, y: f32, w: f32, h: f32) -> Crop {
    Crop {
        x,
        y,
        width: w,
        height: h,
        angle: 0.0,
    }
}

/// A 400x400 image with a centered crop occupying the middle half: screen
/// rect (100,100)-(300,300), comfortably larger than the 40px rotate band so
/// each edge has a full-length zone to probe.
fn fixture() -> (egui::Rect, Crop) {
    let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 400.0));
    (img, crop(0.25, 0.25, 0.5, 0.5))
}

#[test]
fn rotate_zone_surrounds_every_edge() {
    let (img, c) = fixture();
    // Mid-span of each edge, 28px out: past the resize handles' reach, inside
    // the rotate band. Corners-only hit-testing missed all four (#415).
    for (label, p) in [
        ("left", egui::pos2(72.0, 200.0)),
        ("right", egui::pos2(328.0, 200.0)),
        ("top", egui::pos2(200.0, 72.0)),
        ("bottom", egui::pos2(200.0, 328.0)),
    ] {
        assert_eq!(pick_handle(img, &c, p), None, "{label} edge, resize");
        assert!(pick_rotate(img, &c, p), "{label} edge, rotate");
    }
}

#[test]
fn rotate_zone_still_covers_every_corner() {
    let (img, c) = fixture();
    // Diagonally out from each corner, ~28px away.
    for (label, p) in [
        ("top-left", egui::pos2(80.0, 80.0)),
        ("top-right", egui::pos2(320.0, 80.0)),
        ("bottom-left", egui::pos2(80.0, 320.0)),
        ("bottom-right", egui::pos2(320.0, 320.0)),
    ] {
        assert_eq!(pick_handle(img, &c, p), None, "{label}, resize");
        assert!(pick_rotate(img, &c, p), "{label}, rotate");
    }
}

#[test]
fn resize_handles_win_the_inner_band() {
    let (img, c) = fixture();
    // Just inside HANDLE_HIT_RADIUS of the left edge: the resize handle
    // claims it, and rotate must not, or the edge zone would steal presses
    // meant for the handle.
    let p = egui::pos2(100.0 - HANDLE_HIT_RADIUS + 1.0, 200.0);
    assert_eq!(pick_handle(img, &c, p), Some(crate::crop::Handle::Left));
    assert!(!pick_rotate(img, &c, p));
    // Inside the rect proper is Move territory, never rotate.
    assert!(!pick_rotate(img, &c, egui::pos2(200.0, 200.0)));
}

#[test]
fn rotate_zone_ends_at_the_outer_reach() {
    let (img, c) = fixture();
    // The band's boundaries, probed along the left edge's normal.
    let at = |d: f32| egui::pos2(100.0 - d, 200.0);
    assert!(
        !pick_rotate(img, &c, at(HANDLE_HIT_RADIUS)),
        "inner boundary"
    );
    assert!(pick_rotate(img, &c, at(HANDLE_HIT_RADIUS + 0.5)));
    assert!(
        pick_rotate(img, &c, at(ROTATE_HIT_RADIUS)),
        "outer boundary"
    );
    assert!(!pick_rotate(img, &c, at(ROTATE_HIT_RADIUS + 0.5)));
    // Past the outer reach along the same normal: pans the view, doesn't
    // rotate. Probed relative to the constant rather than at a fixed screen
    // point, because the band is now wide enough to cover a whole small
    // preview's margin — a literal corner probe would only test the fixture.
    assert!(!pick_rotate(img, &c, at(ROTATE_HIT_RADIUS * 2.0)));
}

#[test]
fn corner_reach_is_radial_not_square() {
    let (img, c) = fixture();
    // Diagonally out from the top-left corner by just over the outer reach:
    // the distance-to-rect measure rounds the corner, so this is outside.
    let d = (ROTATE_HIT_RADIUS + 2.0) / 2.0_f32.sqrt();
    assert!(!pick_rotate(img, &c, egui::pos2(100.0 - d, 100.0 - d)));
    let d = (ROTATE_HIT_RADIUS - 2.0) / 2.0_f32.sqrt();
    assert!(pick_rotate(img, &c, egui::pos2(100.0 - d, 100.0 - d)));
}

#[test]
fn ruler_correction_levels_to_the_nearest_axis() {
    // Nearly horizontal, sloping down-right on screen → the image must
    // turn counter-clockwise (negative) to level it.
    let c = ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(100.0, 10.0)).unwrap();
    assert!((c - (-5.71)).abs() < 0.05);
    // Nearly vertical, leaning right → clockwise (positive) to plumb.
    let c = ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(10.0, 100.0)).unwrap();
    assert!((c - 5.71).abs() < 0.05);
    // Only the line matters, not the stroke direction.
    let a = ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(100.0, 10.0)).unwrap();
    let b = ruler_correction(egui::pos2(100.0, 10.0), egui::pos2(0.0, 0.0)).unwrap();
    assert!((a - b).abs() < 1e-4);
    // Too short to read a direction from.
    assert!(ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(3.0, 2.0)).is_none());
}

#[test]
fn angle_delta_takes_the_short_way_around() {
    assert!((angle_delta(10.0, 30.0) - 20.0).abs() < 1e-4);
    assert!((angle_delta(30.0, 10.0) + 20.0).abs() < 1e-4);
    // Across the ±180 seam.
    assert!((angle_delta(170.0, -170.0) - 20.0).abs() < 1e-4);
    assert!((angle_delta(-170.0, 170.0) + 20.0).abs() < 1e-4);
}

#[test]
fn pointer_angle_is_clockwise_positive() {
    let c = egui::pos2(0.0, 0.0);
    assert!(
        pointer_angle(c, egui::pos2(10.0, 0.0)).abs() < 1e-4,
        "right is 0"
    );
    // Screen y grows downward, so below the center is +90°.
    assert!((pointer_angle(c, egui::pos2(0.0, 10.0)) - 90.0).abs() < 1e-4);
    assert!((pointer_angle(c, egui::pos2(0.0, -10.0)) + 90.0).abs() < 1e-4);
}
