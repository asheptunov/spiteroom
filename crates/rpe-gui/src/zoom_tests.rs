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
        if zoom.mode != ZoomMode::Loupe {
            assert!((rect.min - (vp.center() - center * rect.size())).length() < 0.001);
        }
    }
    assert!((zoom.percent().unwrap() - 80.).abs() < 1e-3);
    zoom.toggle(None);
    assert_eq!(zoom.image_rect(vp, full, 1.), fit);
}

#[test]
fn loupe_stays_zoomed_in_when_switching_to_a_lower_resolution_photo() {
    // #853: zooming in on a high-res photo with Space/click and stepping to a
    // much lower-res photo on a HiDPI display must stay zoomed in rather than
    // shrinking below Fit to 1:1.
    let outer = Rect::from_min_size(Pos2::ZERO, Vec2::new(1512., 982.));
    let inner = Rect::from_center_size(outer.center(), Vec2::new(1185., 634.));
    let ppp = 2.0;
    let high_res = Vec2::new(6000., 4000.);
    let low_res = Vec2::new(1600., 1067.);

    let mut zoom = PreviewZoom::default();
    let fit_low = zoom.image_rect_in(inner, inner.size(), low_res, ppp);
    let fit_high = zoom.image_rect_in(inner, inner.size(), high_res, ppp);

    // Toggle zoom on the high-res photo: crisp 1:1 (100%).
    zoom.toggle(None);
    let zoomed_high = zoom.image_rect_in(outer, inner.size(), high_res, ppp);
    assert!(!zoom.is_fit());
    assert!((zoom.percent().unwrap() - 100.).abs() < 1e-3);
    assert!(zoomed_high.width() > fit_high.width());

    // Switch to the lower-res photo: must stay zoomed IN past its Fit size.
    let zoomed_low = zoom.image_rect_in(outer, inner.size(), low_res, ppp);
    assert!(!zoom.is_fit());
    assert!(
        zoomed_low.width() > fit_low.width() * 1.5,
        "low-res photo should stay zoomed in past Fit ({} vs fit {})",
        zoomed_low.width(),
        fit_low.width()
    );
    assert!(zoom.overflows());

    // Switch back to the high-res photo: returns to crisp 1:1.
    let back_high = zoom.image_rect_in(outer, inner.size(), high_res, ppp);
    assert!((zoom.percent().unwrap() - 100.).abs() < 1e-3);
    assert_eq!(back_high.size(), zoomed_high.size());

    // Switch to the low-res photo and click/toggle back to Fit: both return to Fit.
    zoom.image_rect_in(outer, inner.size(), low_res, ppp);
    zoom.toggle(None);
    assert!(zoom.is_fit());
    assert_eq!(
        zoom.image_rect_in(inner, inner.size(), low_res, ppp),
        fit_low
    );
    assert_eq!(
        zoom.image_rect_in(inner, inner.size(), high_res, ppp),
        fit_high
    );
}

#[test]
fn loupe_on_small_or_heavily_cropped_photo_zooms_in_and_pins_anchor() {
    let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.));
    let ppp = 2.0;
    // Heavy crop whose Fit scale is already well above 200%.
    let small = Vec2::new(600., 400.);
    let mut zoom = PreviewZoom::default();
    let fit = zoom.image_rect(vp, small, ppp);
    let fit_pct = zoom.percent().unwrap();
    assert!(fit_pct > 200.0, "test expects Fit > 200%, got {fit_pct}");

    let anchor = pos2(720., 310.);
    let before_uv = (anchor - fit.min) / fit.size();
    zoom.toggle(Some(anchor));
    let zoomed = zoom.image_rect(vp, small, ppp);
    assert!(!zoom.is_fit());
    assert!(
        zoomed.width() > fit.width() * 1.5,
        "Space/click must zoom in past Fit even above 200%"
    );
    let after_uv = (anchor - zoomed.min) / zoomed.size();
    assert!((after_uv - before_uv).length() < 1e-3);

    zoom.toggle(None);
    assert!(zoom.is_fit());
    assert_eq!(zoom.image_rect(vp, small, ppp), fit);
}

#[test]
fn relative_zoom_stays_consistent_across_orientations_and_does_not_poison_toggle() {
    let outer = Rect::from_min_size(Pos2::ZERO, Vec2::new(1512., 982.));
    let inner = Rect::from_center_size(outer.center(), Vec2::new(1185., 634.));
    let ppp = 2.0;
    let portrait = Vec2::new(4000., 6000.);
    let landscape = Vec2::new(6000., 4000.);
    let small = Vec2::new(1600., 1067.);

    let mut zoom = PreviewZoom::default();
    let fit_portrait = zoom.image_rect_in(inner, inner.size(), portrait, ppp);
    let fit_portrait_pct = zoom.percent().unwrap();

    // One zoom-in step from Fit on Portrait: gallery viewport expands to `outer`,
    // yet magnification stays exactly `KEY_STEP × Fit` with no jump.
    zoom.zoom_by(KEY_STEP, None);
    let zoomed_portrait = zoom.image_rect_in(outer, inner.size(), portrait, ppp);
    assert!((zoom.percent().unwrap() / fit_portrait_pct - KEY_STEP).abs() < 1e-3);
    assert!((zoomed_portrait.height() / fit_portrait.height() - KEY_STEP).abs() < 1e-3);

    // Switching to Landscape or a lower-res photo keeps the same `KEY_STEP × Fit`
    // zoom-in instead of dropping below Fit.
    for next in [landscape, small] {
        let mut ref_fit = PreviewZoom::default();
        let fit_next = ref_fit.image_rect_in(inner, inner.size(), next, ppp);
        let zoomed_next = zoom.image_rect_in(outer, inner.size(), next, ppp);
        assert!(
            (zoomed_next.width() / fit_next.width() - KEY_STEP).abs() < 1e-3,
            "expected {KEY_STEP}x Fit on {next:?}, got {}",
            zoomed_next.width() / fit_next.width()
        );
    }

    // Deliberate zoom-out below Fit stays zoomed out across photos, and does
    // not poison Space/click once returned to Fit.
    zoom.toggle(None);
    zoom.image_rect_in(inner, inner.size(), landscape, ppp);
    zoom.zoom_by(0.5, None);
    let out_landscape = zoom.image_rect_in(outer, inner.size(), landscape, ppp);
    let out_small = zoom.image_rect_in(outer, inner.size(), small, ppp);
    let mut ref_fit = PreviewZoom::default();
    let fit_landscape = ref_fit.image_rect_in(inner, inner.size(), landscape, ppp);
    let fit_small = ref_fit.image_rect_in(inner, inner.size(), small, ppp);
    assert!((out_landscape.width() / fit_landscape.width() - 0.5).abs() < 1e-3);
    assert!((out_small.width() / fit_small.width() - 0.5).abs() < 1e-3);

    // Toggle back to Fit, then toggle again: Space enters Loupe (1:1), not 0.5x Fit.
    zoom.toggle(None);
    zoom.image_rect_in(inner, inner.size(), landscape, ppp);
    zoom.toggle(None);
    zoom.image_rect_in(outer, inner.size(), landscape, ppp);
    assert!((zoom.percent().unwrap() - 100.).abs() < 1e-3);
}

#[test]
fn a_photo_beside_a_panel_keeps_its_place_as_it_zooms() {
    let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0));
    // A panel on the right leaves the photo a room left of the middle.
    let room = Rect::from_min_max(Pos2::new(54.0, 142.0), Pos2::new(890.0, 678.0));
    let full = Vec2::new(6000.0, 4000.0);
    let pointer = Some(Pos2::new(200.0, 250.0));
    let mut zoom = PreviewZoom::default();
    let paint = |z: &mut PreviewZoom| z.image_rect_beside(room, window, full, 1.0);
    let mut last = paint(&mut zoom);
    assert!((last.center() - room.center()).length() < 0.1);
    // Out a little, then a long way in, in steps as small as a pinch's.
    for i in 0..220 {
        zoom.zoom_by(if i < 20 { 0.99 } else { 1.01 }, pointer);
        let next = paint(&mut zoom);
        if next.width() < 2.0 * room.center().x && next.height() < 2.0 * room.center().y {
            assert!((next.center() - room.center()).length() < 0.1, "{next:?}");
        }
        let jump = (next.center() - last.center()).length();
        assert!(jump < 0.02 * next.width(), "{last:?} {next:?}");
        last = next;
    }
    assert!(zoom.overflows());
    // Every part of it can still be brought clear of the panel.
    zoom.pan(Vec2::splat(-9000.0));
    last = paint(&mut zoom);
    let corner = last.right_bottom();
    assert!(corner.x < room.right() + 60.0, "{corner:?}");
    // And back out to where it started, without a jump.
    for _ in 0..200 {
        zoom.zoom_by(0.99, pointer);
        let next = paint(&mut zoom);
        let jump = (next.center() - last.center()).length();
        assert!(jump < 0.03 * last.width(), "{last:?} {next:?}");
        last = next;
    }
    assert!((last.center() - room.center()).length() < 0.1);
}

#[test]
fn a_panel_moves_a_photo_at_every_zoom_level() {
    let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0));
    let plain = Rect::from_min_max(Pos2::new(111.0, 142.0), Pos2::new(1169.0, 678.0));
    let beside = Rect::from_min_max(Pos2::new(54.0, 142.0), Pos2::new(890.0, 678.0));
    let full = Vec2::new(6000.0, 4000.0);
    for factor in [0.7, 0.98, 1.05, 1.3, 6.0] {
        let mut zoom = PreviewZoom::default();
        zoom.image_rect_beside(plain, window, full, 1.0);
        zoom.zoom_by(factor, None);
        let before = zoom.image_rect_beside(plain, window, full, 1.0);
        let after = zoom.image_rect_beside(beside, window, full, 1.0);
        let moved = after.center().x - before.center().x;
        let wanted = beside.center().x - plain.center().x;
        assert!((moved - wanted).abs() < 0.1, "{factor}: {moved}");
        assert!((after.width() - before.width()).abs() < 0.1, "{factor}");
    }
}
