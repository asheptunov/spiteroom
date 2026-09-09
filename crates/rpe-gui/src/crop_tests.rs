use super::*;

fn crop(x: f32, y: f32, w: f32, h: f32) -> Crop {
    Crop {
        x,
        y,
        width: w,
        height: h,
        angle: 0.0,
    }
}

#[test]
fn move_translates_and_clamps_to_bounds() {
    let c = crop(0.4, 0.4, 0.2, 0.2);
    // Ordinary move.
    let m = apply_drag(c, Handle::Move, 0.1, -0.1);
    assert!((m.x - 0.5).abs() < 1e-6 && (m.y - 0.3).abs() < 1e-6);
    assert_eq!((m.width, m.height), (0.2, 0.2));
    // Over-drag right/up: clamps so the rect stays inside [0,1].
    let m = apply_drag(c, Handle::Move, 5.0, -5.0);
    assert!((m.x - 0.8).abs() < 1e-6, "x pinned to 1-width");
    assert!((m.y - 0.0).abs() < 1e-6, "y pinned to 0");
}

#[test]
fn corner_resizes_two_edges() {
    let c = crop(0.2, 0.2, 0.6, 0.6);
    let r = apply_drag(c, Handle::TopLeft, 0.1, 0.05);
    assert!((r.x - 0.3).abs() < 1e-6);
    assert!((r.y - 0.25).abs() < 1e-6);
    assert!((r.width - 0.5).abs() < 1e-6, "left edge moved in");
    assert!((r.height - 0.55).abs() < 1e-6, "top edge moved in");
}

#[test]
fn edge_resize_leaves_other_axis_alone() {
    let c = crop(0.2, 0.2, 0.6, 0.6);
    let r = apply_drag(c, Handle::Right, -0.2, 0.0);
    assert!((r.x - 0.2).abs() < 1e-6);
    assert!((r.width - 0.4).abs() < 1e-6);
    assert_eq!((r.y, r.height), (0.2, 0.6));
}

#[test]
fn resize_respects_min_and_bounds() {
    let c = crop(0.2, 0.2, 0.6, 0.6);
    // Drag the left edge way past the right edge: pinned to right - MIN_CROP.
    let r = apply_drag(c, Handle::Left, 5.0, 0.0);
    assert!((r.width - MIN_CROP).abs() < 1e-6, "clamped to min width");
    assert!(r.x + r.width <= 0.8 + 1e-6, "right edge unmoved at 0.8");
    // Drag the right edge past the image edge: pinned to 1.0.
    let r = apply_drag(c, Handle::Right, 5.0, 0.0);
    assert!((r.x + r.width - 1.0).abs() < 1e-6);
}

#[test]
fn angle_is_preserved() {
    let mut c = crop(0.2, 0.2, 0.6, 0.6);
    c.angle = 3.5;
    assert_eq!(apply_drag(c, Handle::Move, 0.1, 0.0).angle, 3.5);
    assert_eq!(apply_drag(c, Handle::BottomRight, -0.1, -0.1).angle, 3.5);
}

#[test]
fn pick_prefers_handle_then_move_then_none() {
    // A rect large enough that its interior has room clear of the
    // corner/edge hit bands.
    let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 400.0));
    let c = crop(0.1, 0.1, 0.7, 0.7); // screen rect (40,40)-(320,320), center (180,180)
                                      // Near the top-left corner handle at (40,40).
    assert_eq!(
        pick_handle(img, &c, egui::pos2(42.0, 43.0)),
        Some(Handle::TopLeft)
    );
    // Center → Move.
    assert_eq!(
        pick_handle(img, &c, egui::pos2(180.0, 180.0)),
        Some(Handle::Move)
    );
    // Interior but off-center, clear of the handle bands → still Move: the
    // whole crop region drags (#417).
    assert_eq!(
        pick_handle(img, &c, egui::pos2(100.0, 100.0)),
        Some(Handle::Move)
    );
    // On the dimmed margin → nothing.
    assert_eq!(pick_handle(img, &c, egui::pos2(5.0, 5.0)), None);
}

#[test]
fn interior_is_move_everywhere() {
    let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 400.0));
    let c = crop(0.1, 0.1, 0.7, 0.7); // screen rect (40,40)-(320,320), center (180,180)
    for p in [
        egui::pos2(180.0, 180.0), // center
        egui::pos2(100.0, 100.0), // off-center
        egui::pos2(300.0, 60.0),  // near a corner, but clear of its hit band
        egui::pos2(180.0, 60.0),  // just inside the top edge's band
    ] {
        assert_eq!(pick_handle(img, &c, p), Some(Handle::Move), "at {p:?}");
    }
    // Outside the rect there is no move gesture — that region pans.
    assert_eq!(pick_handle(img, &c, egui::pos2(360.0, 180.0)), None);
    assert_eq!(pick_handle(img, &c, egui::pos2(5.0, 5.0)), None);
}

/// A crop whose footprint fills the frame is pinned by `move_clamped`, so a
/// move gesture there could only be a no-op — callers fall through to a pan
/// rather than offering a grab cursor for it (#417).
#[test]
fn can_move_is_false_only_when_the_crop_fills_the_frame() {
    // Full frame: no room on either axis.
    assert!(!can_move(&crop(0.0, 0.0, 1.0, 1.0), 1.5));
    // Full width but short: still free vertically.
    assert!(can_move(&crop(0.0, 0.2, 1.0, 0.5), 1.5));
    // Full height but narrow: still free horizontally.
    assert!(can_move(&crop(0.2, 0.0, 0.5, 1.0), 1.5));
    // An ordinary inset crop moves on both axes.
    assert!(can_move(&crop(0.2, 0.2, 0.4, 0.4), 1.5));
    // Straightening a full-frame crop shrinks it to fit, so it gains room.
    let straightened = fit_angle(crop(0.0, 0.0, 1.0, 1.0), 5.0, 1.5);
    assert!(can_move(&straightened, 1.5));
}

/// The guard above must agree with what `move_clamped` actually does.
#[test]
fn a_full_frame_move_really_is_a_no_op() {
    let full = crop(0.0, 0.0, 1.0, 1.0);
    assert_eq!(move_clamped(full, 0.25, 0.25, 1.5), full);
}

#[test]
fn corner_and_edge_still_win_over_move() {
    // Corner and edge bands must keep priority over the interior's Move now
    // that Move claims the whole rect.
    let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    let c = crop(0.2, 0.25, 0.6, 0.2); // screen rect (20,25)-(80,45), center (50,35)
                                       // Top-left corner: within the corner radius — corner wins.
    assert_eq!(
        pick_handle(img, &c, egui::pos2(21.0, 26.0)),
        Some(Handle::TopLeft)
    );
    // On the top edge, far from either corner — edge wins over Move.
    assert_eq!(
        pick_handle(img, &c, egui::pos2(50.0, 25.0)),
        Some(Handle::Top)
    );
}

#[test]
fn edge_is_grabbable_along_its_whole_length() {
    let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    let c = crop(0.2, 0.2, 0.6, 0.6); // screen rect (20,20)-(80,80)
                                      // Left edge well below its midpoint (y=50) and clear of the
                                      // corner zones — the old midpoint-anchor logic would miss this.
    assert_eq!(
        pick_handle(img, &c, egui::pos2(22.0, 63.0)),
        Some(Handle::Left)
    );
    // Bottom edge off to the right, still an edge (not the corner).
    assert_eq!(
        pick_handle(img, &c, egui::pos2(63.0, 79.0)),
        Some(Handle::Bottom)
    );
    // A corner still wins over its two edges in the shared zone.
    assert_eq!(
        pick_handle(img, &c, egui::pos2(21.0, 21.0)),
        Some(Handle::TopLeft)
    );
}

// Normalized w/h of a crop, the quantity ratio locks hold constant.
fn nratio(c: &Crop) -> f32 {
    c.width / c.height
}

#[test]
fn aspect_ratio_pixel_and_normalized() {
    // Original resolves to the image aspect, so its normalized ratio is 1
    // (a full-frame-shaped rect) regardless of the image.
    assert!((AspectRatio::Original.pixel_ratio(1.5) - 1.5).abs() < 1e-6);
    assert!((AspectRatio::Original.normalized(1.5) - 1.0).abs() < 1e-6);
    // A square (1:1) on a 3:2 image needs a taller-than-wide normalized rect.
    assert!((AspectRatio::Ratio(1, 1).pixel_ratio(1.5) - 1.0).abs() < 1e-6);
    assert!((AspectRatio::Ratio(1, 1).normalized(1.5) - (1.0 / 1.5)).abs() < 1e-6);
}

#[test]
fn aspect_ratio_flip_and_flippable() {
    assert_eq!(AspectRatio::Ratio(4, 3).flipped(), AspectRatio::Ratio(3, 4));
    assert!(AspectRatio::Ratio(4, 3).is_flippable());
    assert!(!AspectRatio::Ratio(1, 1).is_flippable());
    // Original flips to the reciprocal of the image's own aspect and back.
    assert!(AspectRatio::Original.is_flippable());
    assert_eq!(
        AspectRatio::Original.flipped(),
        AspectRatio::OriginalFlipped
    );
    assert_eq!(
        AspectRatio::OriginalFlipped.flipped(),
        AspectRatio::Original
    );
    assert!((AspectRatio::OriginalFlipped.pixel_ratio(1.5) - 1.0 / 1.5).abs() < 1e-6);
}

#[test]
fn fit_ratio_shrinks_longer_axis_and_holds_center() {
    // A wide rect fit to k=1 trims width, keeping center and staying inside.
    let c = crop(0.1, 0.3, 0.8, 0.4); // center (0.5, 0.5)
    let f = fit_ratio(c, 1.0);
    assert!((nratio(&f) - 1.0).abs() < 1e-6);
    assert!((f.x + f.width / 2.0 - 0.5).abs() < 1e-6);
    assert!((f.y + f.height / 2.0 - 0.5).abs() < 1e-6);
    assert!(f.x >= c.x - 1e-6 && f.x + f.width <= c.x + c.width + 1e-6);
}

#[test]
fn locked_corner_holds_ratio() {
    let c = crop(0.2, 0.2, 0.4, 0.4); // k=1
                                      // Drag the bottom-right corner outward; ratio stays 1, top-left fixed.
    let r = apply_drag_ratio(c, Handle::BottomRight, 0.2, 0.05, 1.0);
    assert!((nratio(&r) - 1.0).abs() < 1e-4, "ratio held");
    assert!(
        (r.x - 0.2).abs() < 1e-6 && (r.y - 0.2).abs() < 1e-6,
        "anchor fixed"
    );
    assert!(r.width > 0.4, "grew");
}

#[test]
fn locked_corner_clamps_to_bounds_keeping_ratio() {
    let c = crop(0.2, 0.2, 0.4, 0.4);
    // Over-drag past the image edge: bounded but ratio preserved.
    let r = apply_drag_ratio(c, Handle::BottomRight, 5.0, 5.0, 1.0);
    assert!((nratio(&r) - 1.0).abs() < 1e-4);
    assert!(r.x + r.width <= 1.0 + 1e-6 && r.y + r.height <= 1.0 + 1e-6);
}

#[test]
fn locked_edge_centers_perpendicular_axis() {
    let c = crop(0.2, 0.4, 0.2, 0.2); // center (0.3, 0.5)
                                      // Widen via the right edge; height follows to hold ratio, centered on cy.
    let r = apply_drag_ratio(c, Handle::Right, 0.2, 0.0, 1.0);
    assert!((nratio(&r) - 1.0).abs() < 1e-4);
    assert!(
        (r.y + r.height / 2.0 - 0.5).abs() < 1e-6,
        "stays centered on cy"
    );
    assert!(r.width > 0.2, "widened");
}

#[test]
fn flip_crossed_at_the_square_boundary() {
    // Square image so pixel aspect == normalized aspect.
    let c = crop(0.2, 0.2, 0.6, 0.3); // landscape-ish, br corner at (0.8,0.5)
                                      // Landscape ratio (2:1). Drag br corner down so it becomes portrait.
    assert!(flip_crossed(&c, Handle::BottomRight, -0.4, 0.6, 1.0, 2.0));
    // Small drag that stays landscape: no flip.
    assert!(!flip_crossed(&c, Handle::BottomRight, 0.05, 0.0, 1.0, 2.0));
    // Edge handles never flip.
    assert!(!flip_crossed(&c, Handle::Right, -0.4, 0.6, 1.0, 2.0));
}

#[test]
fn flip_has_a_grace_zone_past_the_diagonal() {
    // Landscape 2:1 lock, anchor at (0.2, 0.2), br corner at (0.8, 0.5).
    let c = crop(0.2, 0.2, 0.6, 0.3);
    // Target corner (0.5, 0.53): extents (0.3, 0.33) — past square but
    // inside the grace band, so no flip yet.
    assert!(!flip_crossed(&c, Handle::BottomRight, -0.3, 0.03, 1.0, 2.0));
    // Target corner (0.5, 0.6): extents (0.3, 0.4) — decisively past.
    assert!(flip_crossed(&c, Handle::BottomRight, -0.3, 0.1, 1.0, 2.0));
}

#[test]
fn flip_fit_swaps_pixel_extents_and_round_trips() {
    // 3:2 image (aspect 1.5): a centered square-normalized rect is 1.5:1
    // in pixels; flipping swaps the pixel extents about the center.
    let c = crop(0.25, 0.25, 0.5, 0.5);
    let f = flip_fit(c, 1.5);
    assert!((f.width - 0.5 / 1.5).abs() < 1e-6);
    assert!((f.height - 0.75).abs() < 1e-6);
    assert!((f.x + f.width / 2.0 - 0.5).abs() < 1e-6, "center held");
    // Round trip restores the original rect — no ratcheting smaller.
    let back = flip_fit(f, 1.5);
    assert!((back.width - c.width).abs() < 1e-6);
    assert!((back.height - c.height).abs() < 1e-6);
}

#[test]
fn flip_fit_clamps_overflow_then_stabilizes() {
    // Full-width sliver on a 3:2 image: the swapped height (1.0 * 1.5)
    // overflows, so the flip shrinks uniformly, holding the flipped ratio.
    let c = crop(0.0, 0.4, 1.0, 0.2);
    let f = flip_fit(c, 1.5);
    assert!(f.width <= 1.0 + 1e-6 && f.height <= 1.0 + 1e-6);
    let px = |c: &Crop| (c.width / c.height) * 1.5;
    assert!(
        (px(&f) - 1.0 / px(&c)).abs() < 1e-4,
        "reciprocal ratio held"
    );
    // Once it fits, further flips cycle between two rects without shrinking.
    let f2 = flip_fit(f, 1.5);
    let f3 = flip_fit(f2, 1.5);
    assert!((f3.width - f.width).abs() < 1e-6);
    assert!((f3.height - f.height).abs() < 1e-6);
}

// ---- straighten geometry ----

#[test]
fn fits_rotated_accounts_for_angle() {
    let c = crop(0.0, 0.0, 1.0, 1.0);
    assert!(fits_rotated(&c, 1.0));
    let mut tilted = c;
    tilted.angle = 10.0;
    assert!(
        !fits_rotated(&tilted, 1.0),
        "a full-frame crop can't rotate without spilling outside"
    );
}

#[test]
fn fit_angle_shrinks_about_center_and_fits() {
    let base = crop(0.0, 0.0, 1.0, 1.0);
    let f = fit_angle(base, 45.0, 1.0);
    assert_eq!(f.angle, 45.0);
    assert!(fits_rotated(&f, 1.0));
    // Center held; a square at 45° shrinks by exactly 1/√2.
    assert!((f.x + f.width / 2.0 - 0.5).abs() < 1e-4);
    assert!((f.y + f.height / 2.0 - 0.5).abs() < 1e-4);
    assert!((f.width - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
    assert!((f.height - f.width).abs() < 1e-6, "shape preserved");
}

#[test]
fn fit_angle_from_base_grows_back_at_level() {
    let base = crop(0.1, 0.2, 0.8, 0.6);
    let tilted = fit_angle(base, 30.0, 1.5);
    assert!(fits_rotated(&tilted, 1.5));
    assert!(tilted.width < base.width, "tilting shrinks");
    // Re-fitting the same base at 0° restores it exactly: within one
    // rotate gesture, sweeping back toward level un-shrinks the rect.
    let back = fit_angle(base, 0.0, 1.5);
    assert!((back.x - base.x).abs() < 1e-6);
    assert!((back.y - base.y).abs() < 1e-6);
    assert!((back.width - base.width).abs() < 1e-6);
    assert!((back.height - base.height).abs() < 1e-6);
}

#[test]
fn fit_angle_slides_a_cornered_rect_instead_of_collapsing() {
    // A min-size rect wedged in the image corner: center-held shrinking
    // would collapse it below MIN_CROP, so it holds size and slides inward.
    let base = crop(0.0, 0.0, MIN_CROP, MIN_CROP);
    let f = fit_angle(base, 45.0, 1.0);
    assert!(fits_rotated(&f, 1.0));
    assert!((f.width - MIN_CROP).abs() < 1e-6, "size held at the floor");
    assert!(f.x > 0.0 && f.y > 0.0, "slid inward off the corner");
}

#[test]
fn move_clamped_stops_at_the_rotated_footprint() {
    // At level it matches the plain Move clamp…
    let c = crop(0.3, 0.3, 0.4, 0.4);
    let m = move_clamped(c, 5.0, 0.0, 1.0);
    assert!((m.x - 0.6).abs() < 1e-6);
    // …tilted 45°, the footprint is √2 wider, so it stops sooner.
    let mut tilted = c;
    tilted.angle = 45.0;
    let m = move_clamped(tilted, 5.0, 0.0, 1.0);
    let ex = 0.4 * std::f32::consts::FRAC_1_SQRT_2;
    assert!((m.x + 0.2 - (1.0 - ex)).abs() < 1e-4);
    assert!(fits_rotated(&m, 1.0));
}

#[test]
fn drag_matches_plain_apply_at_level() {
    let c = crop(0.2, 0.2, 0.6, 0.6);
    assert_eq!(
        drag(c, Handle::Right, -0.2, 0.0, None, 1.0),
        apply_drag(c, Handle::Right, -0.2, 0.0)
    );
    // Move goes through the center-based clamp, so allow float round-off.
    let (m, a) = (
        drag(c, Handle::Move, 0.1, 0.0, None, 1.0),
        apply_drag(c, Handle::Move, 0.1, 0.0),
    );
    assert!((m.x - a.x).abs() < 1e-6 && (m.y - a.y).abs() < 1e-6);
    assert_eq!((m.width, m.height), (a.width, a.height));
}

#[test]
fn drag_stops_a_resize_at_the_rotated_footprint() {
    // A tilted crop being widened grows only until its footprint touches
    // the frame, then holds — never producing black corners.
    let mut c = fit_angle(crop(0.25, 0.25, 0.5, 0.5), 20.0, 1.0);
    for _ in 0..100 {
        c = drag(c, Handle::Right, 0.01, 0.0, None, 1.0);
    }
    assert!(fits_rotated(&c, 1.0));
    assert!(c.width > 0.5, "grew until the rotated bound");
    assert!(c.x + c.width < 1.0, "stopped short of the frame edge");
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
fn pick_rotate_only_outside_near_corners() {
    let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    let c = crop(0.4, 0.4, 0.2, 0.2); // screen rect (40,40)-(60,60)
                                      // Outside the top-left corner, past the resize handle's reach:
                                      // rotate zone, and pick_handle doesn't claim it.
    let p = egui::pos2(20.0, 25.0); // ~25px from (40,40)
    assert_eq!(pick_handle(img, &c, p), None);
    assert!(pick_rotate(img, &c, p));
    // Inside the rect is Move territory, never rotate.
    assert!(!pick_rotate(img, &c, egui::pos2(50.0, 50.0)));
    // Far out on the margin: nothing.
    assert!(!pick_rotate(img, &c, egui::pos2(5.0, 95.0)));
}

#[test]
fn to_screen_maps_corners() {
    let img = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
    assert_eq!(to_screen(img, 0.0, 0.0), egui::pos2(10.0, 20.0));
    assert_eq!(to_screen(img, 1.0, 1.0), egui::pos2(210.0, 120.0));
    let r = crop_screen_rect(img, &crop(0.5, 0.0, 0.5, 1.0));
    assert_eq!(r.min, egui::pos2(110.0, 20.0));
    assert_eq!(r.max, egui::pos2(210.0, 120.0));
}

// ---- Shift-constrained free drags (#416) --------------------------------
//
// The constraint reuses the padlock's resolvers with the crop's *own* ratio,
// latched at Shift-press time, so these assert the two properties the gesture
// promises: the ratio is held while set, and clearing it resumes freeform from
// the constrained rect rather than jumping.

#[test]
fn constrained_corner_holds_the_crops_own_ratio() {
    // A 2:1 rect — the ratio Shift would latch, not any preset.
    let c = crop(0.1, 0.2, 0.4, 0.2);
    let k = nratio(&c);
    for handle in [Handle::BottomRight, Handle::TopLeft] {
        let r = drag(c, handle, 0.15, 0.15, Some(k), 1.0);
        assert!(
            (nratio(&r) - k).abs() < 1e-4,
            "{handle:?}: ratio held at {k}, got {}",
            nratio(&r)
        );
        // The opposite corner is the anchor and must not have moved.
        let (ax, ay) = handle.opposite().anchor(&c);
        let (rx, ry) = handle.opposite().anchor(&r);
        assert!(
            (ax - rx).abs() < 1e-6 && (ay - ry).abs() < 1e-6,
            "{handle:?}: opposite corner pinned"
        );
    }
}

#[test]
fn constrained_edge_holds_the_edge_opposite_the_handle() {
    // Dragging the right edge leaves the left edge — the one opposite the
    // handle — exactly where it was, on both sides of the rect's own center.
    for c in [crop(0.2, 0.4, 0.2, 0.2), crop(0.6, 0.4, 0.2, 0.2)] {
        let k = nratio(&c);
        let r = apply_drag_ratio(c, Handle::Right, 0.1, 0.0, k);
        assert!((nratio(&r) - k).abs() < 1e-4, "ratio held");
        assert!((r.x - c.x).abs() < 1e-6, "opposite (left) edge pinned");
        assert!(r.width > c.width, "widened");
    }
    // And dragging the left edge holds the right one.
    let c = crop(0.4, 0.4, 0.2, 0.2);
    let k = nratio(&c);
    let r = apply_drag_ratio(c, Handle::Left, -0.1, 0.0, k);
    assert!((nratio(&r) - k).abs() < 1e-4, "ratio held");
    assert!(
        ((r.x + r.width) - (c.x + c.width)).abs() < 1e-6,
        "opposite (right) edge pinned"
    );
}

/// The perpendicular axis grows symmetrically about the crop's centerline, so
/// an edge drag scales toward the opposite edge's *midpoint* rather than
/// toward one of its corners.
#[test]
fn constrained_edge_grows_symmetrically_about_the_centerline() {
    // Dragging a side: symmetry about the horizontal centerline, so the top
    // and bottom edges move outward by equal amounts.
    let c = crop(0.2, 0.35, 0.2, 0.2);
    let k = nratio(&c);
    let cy = c.y + c.height / 2.0;
    let r = apply_drag_ratio(c, Handle::Right, 0.15, 0.0, k);
    assert!((nratio(&r) - k).abs() < 1e-4, "ratio held");
    assert!(r.height > c.height, "grew taller");
    let grew_top = c.y - r.y;
    let grew_bottom = (r.y + r.height) - (c.y + c.height);
    assert!(
        (grew_top - grew_bottom).abs() < 1e-6,
        "top and bottom must move by the same amount: {grew_top} vs {grew_bottom}"
    );
    assert!(
        (r.y + r.height / 2.0 - cy).abs() < 1e-6,
        "the horizontal centerline is the axis of symmetry"
    );

    // Dragging the bottom edge: symmetry about the vertical centerline.
    let c = crop(0.35, 0.2, 0.2, 0.2);
    let k = nratio(&c);
    let cx = c.x + c.width / 2.0;
    let r = apply_drag_ratio(c, Handle::Bottom, 0.0, 0.15, k);
    assert!((nratio(&r) - k).abs() < 1e-4, "ratio held");
    assert!((r.y - c.y).abs() < 1e-6, "opposite (top) edge pinned");
    assert!(r.height > c.height, "grew taller");
    let grew_left = c.x - r.x;
    let grew_right = (r.x + r.width) - (c.x + c.width);
    assert!(
        (grew_left - grew_right).abs() < 1e-6,
        "left and right must move by the same amount: {grew_left} vs {grew_right}"
    );
    assert!(
        (r.x + r.width / 2.0 - cx).abs() < 1e-6,
        "the vertical centerline is the axis of symmetry"
    );
}

#[test]
fn releasing_the_constraint_resumes_freeform_without_a_jump() {
    let c = crop(0.2, 0.2, 0.4, 0.2);
    let k = nratio(&c);
    // Drag with the constraint on...
    let held = drag(c, Handle::BottomRight, 0.15, 0.15, Some(k), 1.0);
    assert!((nratio(&held) - k).abs() < 1e-4, "ratio held while set");
    // ...then release it. The next frame's delta applies to the *constrained*
    // rect, so a zero delta is exactly a no-op: no jump on release.
    let settled = drag(held, Handle::BottomRight, 0.0, 0.0, None, 1.0);
    assert!(
        (settled.x - held.x).abs() < 1e-6
            && (settled.y - held.y).abs() < 1e-6
            && (settled.width - held.width).abs() < 1e-6
            && (settled.height - held.height).abs() < 1e-6,
        "clearing the constraint must not move the rect"
    );
    // And the ratio is free to change again.
    let free = drag(settled, Handle::BottomRight, 0.0, 0.15, None, 1.0);
    assert!(
        (nratio(&free) - k).abs() > 1e-3,
        "freeform again: a one-axis drag now changes the ratio"
    );
}

#[test]
fn constrained_drag_respects_the_rotated_footprint() {
    // A tilted crop, widened hard under the constraint: the ratio holds and
    // the rotated footprint never escapes the frame (no black corners).
    let mut c = fit_angle(crop(0.25, 0.3, 0.5, 0.25), 20.0, 1.0);
    let k = nratio(&c);
    for _ in 0..100 {
        c = drag(c, Handle::BottomRight, 0.01, 0.01, Some(k), 1.0);
    }
    assert!(fits_rotated(&c, 1.0), "footprint stayed inside the frame");
    assert!((nratio(&c) - k).abs() < 1e-3, "ratio held throughout");
}

#[test]
fn constrained_drag_clamped_at_a_bound_still_holds_the_ratio() {
    // Off-center vertically: growing via the right edge runs the symmetric
    // height into the nearer (bottom) bound, so the width must be back-solved
    // rather than left off-ratio.
    let c = crop(0.05, 0.55, 0.3, 0.3);
    let k = nratio(&c);
    let r = apply_drag_ratio(c, Handle::Right, 5.0, 0.0, k);
    assert!(
        (nratio(&r) - k).abs() < 1e-4,
        "ratio survives the clamp, got {}",
        nratio(&r)
    );
    assert!(
        r.y >= -1e-6 && r.y + r.height <= 1.0 + 1e-6,
        "stayed inside the frame vertically: {r:?}"
    );
    assert!(
        r.x >= -1e-6 && r.x + r.width <= 1.0 + 1e-6,
        "stayed inside the frame horizontally: {r:?}"
    );

    // Same on the vertical axis, off-center horizontally.
    let c = crop(0.55, 0.05, 0.3, 0.3);
    let k = nratio(&c);
    let r = apply_drag_ratio(c, Handle::Bottom, 0.0, 5.0, k);
    assert!((nratio(&r) - k).abs() < 1e-4, "ratio survives the clamp");
    assert!(
        r.x >= -1e-6 && r.x + r.width <= 1.0 + 1e-6,
        "stayed inside the frame horizontally: {r:?}"
    );
}
