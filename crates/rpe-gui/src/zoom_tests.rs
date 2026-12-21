//! Unit tests for [`super::PreviewZoom`] — moved out of an inline
//! `#[cfg(test)] mod` to stay under the architecture budget (see
//! `docs/architecture-budgets.md`). Same target, same privacy.

use super::*;
use egui::pos2;

/// 800×600pt viewport at the origin, 4000×3000px image, 1.0 scale.
fn painted() -> PreviewZoom {
    let mut z = PreviewZoom::default();
    z.image_rect(
        Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
        Vec2::new(4000.0, 3000.0),
        1.0,
    );
    z
}

#[test]
fn fit_fills_viewport_and_reports_percent() {
    let mut z = PreviewZoom::default();
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let rect = z.image_rect(vp, Vec2::new(4000.0, 3000.0), 1.0);
    // Same aspect: fit is centered and inset by the gutter on every side.
    assert_eq!(rect.center(), vp.center());
    assert!(vp.contains_rect(rect) && rect != vp);
    let expected_scale = fit_scale_gutter(Vec2::new(4000.0, 3000.0), vp.size());
    assert!((z.percent().unwrap() - expected_scale * 100.0).abs() < 1e-3);
    let expected_downsample = (1.0 / expected_scale).floor().max(1.0) as usize;
    assert_eq!(z.render_downsample(), Some(expected_downsample));
}

#[test]
fn fit_upscales_small_images() {
    let mut z = PreviewZoom::default();
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let rect = z.image_rect(vp, Vec2::new(400.0, 300.0), 1.0);
    // Still upscaled well past 1:1, just inset by the gutter.
    assert_eq!(rect.center(), vp.center());
    let expected_scale = fit_scale_gutter(Vec2::new(400.0, 300.0), vp.size());
    assert!((z.percent().unwrap() - expected_scale * 100.0).abs() < 1e-3);
    assert!(expected_scale > 1.0);
}

#[test]
fn percent_accounts_for_display_scale() {
    let mut z = PreviewZoom::default();
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let full = Vec2::new(4000.0, 3000.0);
    z.image_rect(vp, full, 2.0);
    // points per image px (gutter-inset fit) × 2 device px per point.
    let expected = fit_scale_gutter(full, vp.size()) * 2.0 * 100.0;
    assert!((z.percent().unwrap() - expected).abs() < 1e-3);
}

#[test]
fn toggle_pins_the_anchor_point() {
    let mut z = painted();
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let full = Vec2::new(4000.0, 3000.0);
    // The anchor's image point, computed from the (gutter-inset) fit rect
    // painted by `painted()`.
    let fit_rect_before = z.image_rect(vp, full, 1.0);
    let anchor = pos2(600.0, 150.0);
    let anchor_image_point = (anchor - fit_rect_before.min) / fit_rect_before.size();
    z.toggle(Some(anchor));
    assert!(!z.is_fit());
    assert!((z.percent().unwrap() - 100.0).abs() < 1e-3);
    let rect = z.image_rect(vp, full, 1.0);
    let under_anchor = (anchor - rect.min) / rect.size();
    assert!((under_anchor.x - anchor_image_point.x).abs() < 1e-3);
    assert!((under_anchor.y - anchor_image_point.y).abs() < 1e-3);
    // And back to fit.
    z.toggle(None);
    assert!(z.is_fit());
    assert_eq!(z.image_rect(vp, full, 1.0), fit_rect_before);
}

#[test]
fn zoom_by_clamps_to_limits() {
    let mut z = painted();
    z.zoom_by(1e6, None);
    assert!((z.percent().unwrap() - MAX_ZOOM * 100.0).abs() < 1e-3);
    z.zoom_by(1e-9, None);
    assert!((z.percent().unwrap() - MIN_ZOOM * 100.0).abs() < 1e-3);
}

#[test]
fn pan_clamps_to_image_edges() {
    let mut z = painted();
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let full = Vec2::new(4000.0, 3000.0);
    z.toggle(None); // 100%: image is 4000×3000pt in an 800×600 viewport
    z.image_rect(vp, full, 1.0);
    // Drag the image far right+down: its top-left edge pins to the
    // viewport's, never opening a gap.
    z.pan(Vec2::new(1e6, 1e6));
    let rect = z.image_rect(vp, full, 1.0);
    assert_eq!(rect.min, vp.min);
    // And far left+up: bottom-right edge pins.
    z.pan(Vec2::new(-1e6, -1e6));
    let rect = z.image_rect(vp, full, 1.0);
    assert_eq!(rect.max, vp.max);
}

#[test]
fn pan_is_ignored_in_fit_and_when_zoomed_out() {
    let mut z = painted();
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let full = Vec2::new(4000.0, 3000.0);
    let fit_rect_before = z.image_rect(vp, full, 1.0);
    z.pan(Vec2::new(100.0, 100.0));
    // Fit: unmoved.
    assert_eq!(z.image_rect(vp, full, 1.0), fit_rect_before);
    // Zoomed out below fit: smaller-than-viewport image stays centered.
    z.zoom_by(0.5, None);
    z.pan(Vec2::new(100.0, 100.0));
    let rect = z.image_rect(vp, full, 1.0);
    assert_eq!(rect.center(), vp.center());
}

#[test]
fn a_new_photo_keeps_mode_level_and_anchor() {
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let full = Vec2::new(4000.0, 3000.0);
    let mut z = painted();
    z.toggle(None); // 100%, anchored at the frame center
    z.image_rect(vp, full, 1.0);
    z.pan(Vec2::new(-400.0, -300.0)); // off-center, well inside the clamp
    let anchor = z.center();
    assert!(anchor != Vec2::splat(0.5), "test needs a non-center anchor");

    // Next photo, same dimensions: nothing resets the zoom on a switch, so
    // mode, level and anchor all survive the repaint exactly — the
    // burst-comparison workflow of #406.
    assert!(!z.is_fit());
    z.image_rect(vp, full, 1.0);
    assert!((z.percent().unwrap() - 100.0).abs() < 1e-3);
    assert_eq!(z.center(), anchor);
}

#[test]
fn a_new_aspect_clamps_the_anchor_rather_than_resetting_it() {
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let mut z = painted();
    z.toggle(None);
    z.image_rect(vp, Vec2::new(4000.0, 3000.0), 1.0);
    // Pan hard into the bottom-right corner, then follow it with a photo
    // whose short axis is only just wider than the viewport: the anchor
    // has to move to stay legal, but only as far as the clamp demands.
    z.pan(Vec2::new(-1e6, -1e6));
    let anchor = z.center();
    z.image_rect(vp, Vec2::new(1000.0, 4000.0), 1.0);
    let moved = z.center();
    // x: the image is 1000pt wide against an 800pt viewport, so the legal
    // band is tiny — clamped, but nowhere near a reset to the center.
    let visible_x = 800.0 / 1000.0;
    assert!((moved.x - (1.0 - visible_x / 2.0)).abs() < 1e-3);
    assert!(moved.x > 0.5, "clamped toward the edge it was panned to");
    // y: still far more image than viewport, so the anchor is untouched.
    assert!((moved.y - anchor.y).abs() < 1e-3);
}

#[test]
fn a_new_photo_in_fit_mode_stays_centered() {
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let mut z = painted();
    let rect = z.image_rect(vp, Vec2::new(3000.0, 4000.0), 1.0);
    assert!(z.is_fit());
    assert_eq!(rect.center(), vp.center());
}

#[test]
fn render_downsample_tracks_zoom() {
    let mut z = painted();
    z.toggle(None);
    assert_eq!(z.render_downsample(), Some(1)); // 100% wants full res
    z.zoom_by(0.4, None); // 40%
    assert_eq!(z.render_downsample(), Some(2));
    assert_eq!(PreviewZoom::default().render_downsample(), None);
}

#[test]
fn fit_scale_gutter_insets_bounds() {
    let src = Vec2::new(4000.0, 3000.0);
    let bounds = Vec2::new(800.0, 600.0);
    let plain = fit_scale(src, bounds);
    let gutter = fit_scale_gutter(src, bounds);
    assert!(gutter < plain, "gutter version insets the image");
    // The constraining axis leaves at least FIT_GUTTER of margin per side.
    let margin = (bounds.y - src.y * gutter) / 2.0;
    assert!(margin >= FIT_GUTTER - 1e-3);
}

#[test]
fn fit_scale_gutter_degrades_on_tiny_viewport() {
    let src = Vec2::new(4000.0, 3000.0);
    // Smaller than 2*FIT_GUTTER on both axes.
    let bounds = Vec2::new(40.0, 30.0);
    let scale = fit_scale_gutter(src, bounds);
    assert!(scale.is_finite() && scale > 0.0);
}

#[test]
fn native_window_tracks_pan_and_display_scaling() {
    let mut zoom = painted();
    assert!(zoom.visible_window().is_none());
    zoom.toggle(None);
    // Toggling can invert a non-integral fit scale. Pin an exact center
    // before checking pixel-aligned rectangles, then test partial pixels.
    zoom.center = Vec2::splat(0.5);
    assert_eq!(zoom.visible_window().unwrap().0, (1600, 1200, 800, 600));
    let full = Vec2::new(4000., 3000.);
    zoom.image_rect(
        Rect::from_min_size(pos2(20., 40.), Vec2::new(800., 600.)),
        full,
        2.,
    );
    assert_eq!(zoom.visible_window(), Some(((1200, 900, 1600, 1200), full)));
    zoom.pan(Vec2::new(50., -25.));
    assert_eq!(zoom.visible_window().unwrap().0, (1100, 950, 1600, 1200));
    zoom.pan(Vec2::new(0.2, -0.3));
    assert_eq!(zoom.visible_window().unwrap().0, (1100, 951, 1600, 1200));
    zoom.pan(Vec2::splat(9000.));
    assert_eq!(zoom.visible_window().unwrap().0, (0, 0, 1600, 1200));
    zoom.zoom_by(0.4, None);
    assert!(zoom.visible_window().is_none());
}

#[test]
fn native_paint_uses_one_device_pixel_per_image_pixel() {
    let full = Vec2::new(6000., 4000.);
    for ppp in [1., 1.25, 1.5, 1.7, 1.75, 2.] {
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(1281., 853.) / ppp);
        let mut zoom = PreviewZoom::default();
        zoom.image_rect(vp, full, ppp);
        zoom.toggle(None);
        zoom.zoom_by(KEY_STEP, None);
        zoom.zoom_by(1. / KEY_STEP, None);
        assert!((zoom.percent().unwrap() - 100.).abs() < 0.001);
        for drag in [Vec2::ZERO, Vec2::new(-35.2, 7.33), Vec2::new(301., -185.6)] {
            zoom.pan(drag);
            let rect = zoom.image_rect(vp, full, ppp);
            assert!(rect.min.x < 0. && rect.min.y < 0.);
            // Image::paint_at rounds both ends separately.
            let painted = rect.round_to_pixels(ppp);
            assert_eq!((painted.size() * ppp).round(), full);
            assert!(((rect.min - painted.min) * ppp).length() < 0.001);
        }
    }
}

#[test]
fn pixel_alignment_does_not_quantize_fit_pan_or_other_zoom_levels() {
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(901., 679.));
    let full = Vec2::new(4000., 3000.);
    let mut zoom = PreviewZoom::default();
    let fit = zoom.image_rect(vp, full, 1.);
    assert_eq!(fit.center(), vp.center());
    zoom.toggle(None);
    zoom.pan(Vec2::splat(0.2));
    let start = zoom.image_rect(vp, full, 1.);
    for _ in 0..5 {
        zoom.pan(Vec2::splat(0.2));
        zoom.image_rect(vp, full, 1.);
    }
    assert_eq!(
        zoom.image_rect(vp, full, 1.).min - start.min,
        Vec2::splat(1.)
    );
    let center = zoom.center();
    for factor in [KEY_STEP, 1. / KEY_STEP, 1. / KEY_STEP] {
        zoom.zoom_by(factor, None);
        let rect = zoom.image_rect(vp, full, 1.);
        if zoom.level != 1. {
            assert!((rect.min - (vp.center() - center * rect.size())).length() < 0.001);
        }
    }
    assert_eq!(zoom.percent(), Some(80.));
    zoom.toggle(None);
    assert_eq!(zoom.image_rect(vp, full, 1.), fit);
}
