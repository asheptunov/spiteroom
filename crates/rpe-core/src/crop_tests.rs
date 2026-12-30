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
    assert!((f.width / f.height - 1.0).abs() < 1e-6);
    assert!((f.x + f.width / 2.0 - 0.5).abs() < 1e-6);
    assert!((f.y + f.height / 2.0 - 0.5).abs() < 1e-6);
    assert!(f.x >= c.x - 1e-6 && f.x + f.width <= c.x + c.width + 1e-6);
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
