//! Develop preview zoom/pan state — pure view math, never part of the edit.
//!
//! Zoom levels are expressed as **device pixels per full-resolution image
//! pixel**, so `1.0` is Lightroom's 1:1 view regardless of the preview
//! render's downsample or the OS display scale. "Fit" is a mode, not a level:
//! it tracks the viewport (including upscaling small images to fill it) and
//! is always reachable no matter the limits below.
//!
//! The struct caches the geometry it was last painted with ([`Self::image_rect`])
//! so hotkey handlers ([`crate::RpeApp::handle_keys`]) can zoom about the
//! pointer or viewport center without re-deriving the layout.

use egui::{Pos2, Rect, Vec2};

/// Zoom limits (device px per image px). 5% leaves generous margin for
/// print-border visualization; 200% is plenty past 1:1 for pixel peeping.
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 2.0;

/// Multiplicative step for the Ctrl+= / Ctrl+- hotkeys.
pub const KEY_STEP: f32 = 1.25;

/// Breathing room, in UI points, kept between the fit image and the viewport
/// edge on every side — so a floating hint (e.g. the crop-mode label) always
/// has a margin to sit in instead of overlapping the image. Only insets the
/// *fit* computation; explicit zoom past fit still fills/overflows normally.
pub const FIT_GUTTER: f32 = 32.0;

/// Last-painted geometry: everything needed to map between viewport points
/// and image pixels.
#[derive(Clone, Copy)]
struct Frame {
    /// The preview area, in UI points.
    viewport: Rect,
    /// Full-resolution image size, in image pixels (post-crop).
    full: Vec2,
    /// Device pixels per UI point.
    ppp: f32,
}

/// Fit-vs-zoom state of the develop preview.
pub struct PreviewZoom {
    /// `false`: fit the viewport (the default). `true`: show at `level`.
    zoomed: bool,
    /// Zoom while `zoomed` — and what Space returns to from fit (1.0 = 100%,
    /// Lightroom's default toggle target).
    level: f32,
    /// Image point (normalized 0..=1 per axis) pinned to the viewport center.
    center: Vec2,
    frame: Option<Frame>,
}

impl Default for PreviewZoom {
    fn default() -> Self {
        PreviewZoom {
            zoomed: false,
            level: 1.0,
            center: Vec2::splat(0.5),
            frame: None,
        }
    }
}

impl PreviewZoom {
    /// Whether the preview is in fit-to-viewport mode.
    pub fn is_fit(&self) -> bool {
        !self.zoomed
    }

    /// The image point (normalized 0..=1 per axis) currently pinned to the
    /// viewport center. Shifts as the view pans; exposed so tests can assert a
    /// pan gesture moved the view.
    #[cfg(test)]
    pub fn center(&self) -> Vec2 {
        self.center
    }

    /// Where to paint the image: refreshes the cached geometry, re-clamps the
    /// pan (the viewport may have been resized since the last frame), and
    /// returns the image rect in UI points. May exceed `viewport` — the
    /// caller clips.
    pub fn image_rect(&mut self, viewport: Rect, full: Vec2, ppp: f32) -> Rect {
        let frame = Frame {
            viewport,
            full,
            ppp,
        };
        self.frame = Some(frame);
        self.clamp_center(frame);
        self.rect_in(frame)
    }

    /// Current zoom as a percentage (100 = 1:1 device pixels), or `None`
    /// before the first paint (fit needs the viewport to have a value).
    pub fn percent(&self) -> Option<f32> {
        Some(self.device_scale()? * 100.0)
    }

    /// Shift the view by a pointer drag of `delta` UI points. Clamped so the
    /// image never leaves a gap at a viewport edge; no-op in fit mode.
    pub fn pan(&mut self, delta: Vec2) {
        let Some(frame) = self.frame else { return };
        if !self.zoomed {
            return;
        }
        let size = frame.full * self.scale_points(frame);
        self.center -= delta / size;
        self.clamp_center(frame);
    }

    /// Multiply the current zoom (fit's effective level counts) by `factor`,
    /// keeping the image point at `anchor` stationary (viewport center when
    /// `None`). Enters zoomed mode.
    pub fn zoom_by(&mut self, factor: f32, anchor: Option<Pos2>) {
        let Some(scale) = self.device_scale() else {
            return;
        };
        self.set_level(scale * factor, anchor);
    }

    /// Space / click: fit ↔ the remembered zoom level, zooming in about
    /// `anchor` (Lightroom zooms into the clicked point).
    pub fn toggle(&mut self, anchor: Option<Pos2>) {
        if self.zoomed {
            self.zoomed = false;
            self.center = Vec2::splat(0.5);
        } else {
            self.set_level(self.level, anchor);
        }
    }

    /// Re-center (new photo): the zoom mode and level carry over —
    /// Lightroom-style, so stepping through photos at 1:1 stays at 1:1 — but
    /// the pan is meaningless on a different image.
    pub fn recenter(&mut self) {
        self.center = Vec2::splat(0.5);
    }

    /// The preview render downsample that keeps the current view sharp: the
    /// largest factor whose output still supplies ≥ 1 rendered pixel per
    /// device pixel. `None` before the first paint (caller falls back to a
    /// resolution cap).
    pub fn render_downsample(&self) -> Option<usize> {
        let scale = self.device_scale()?;
        Some((1.0 / scale).floor().max(1.0) as usize)
    }

    /// Device pixels per image pixel of the current view.
    fn device_scale(&self) -> Option<f32> {
        let frame = self.frame?;
        Some(self.scale_points(frame) * frame.ppp)
    }

    /// Jump to `level` (clamped), keeping the image point under `anchor`
    /// stationary on screen.
    fn set_level(&mut self, level: f32, anchor: Option<Pos2>) {
        let Some(frame) = self.frame else { return };
        let old = self.rect_in(frame);
        // A pointer outside the preview (hotkey while over the sliders, say)
        // is no anchor at all; zoom about the view center instead.
        let anchor = anchor
            .filter(|p| frame.viewport.contains(*p))
            .unwrap_or_else(|| frame.viewport.center());
        // Normalized image point under the anchor, to pin across the change.
        let pinned = (anchor - old.min) / old.size();
        self.zoomed = true;
        self.level = level.clamp(MIN_ZOOM, MAX_ZOOM);
        let size = frame.full * self.scale_points(frame);
        self.center = pinned + (frame.viewport.center() - anchor) / size;
        self.clamp_center(frame);
    }

    /// The image rect for the current state, in UI points. (`center` is
    /// always 0.5 in fit mode — every exit from zoomed mode resets it — so
    /// fit comes out centered.)
    fn rect_in(&self, frame: Frame) -> Rect {
        let size = frame.full * self.scale_points(frame);
        Rect::from_min_size(frame.viewport.center() - self.center * size, size)
    }

    /// UI points per image pixel of the current view.
    fn scale_points(&self, frame: Frame) -> f32 {
        if self.zoomed {
            self.level / frame.ppp
        } else {
            fit_scale_gutter(frame.full, frame.viewport.size())
        }
    }

    /// Keep the viewport inside the image where possible: axes on which the
    /// image is larger than the viewport pin so no gap opens at an edge;
    /// smaller axes center.
    fn clamp_center(&mut self, frame: Frame) {
        if !self.zoomed {
            return;
        }
        let size = frame.full * self.scale_points(frame);
        // Viewport extent as a fraction of the image extent, per axis.
        let visible = frame.viewport.size() / size;
        for i in 0..2 {
            self.center[i] = if visible[i] >= 1.0 {
                0.5
            } else {
                self.center[i].clamp(visible[i] / 2.0, 1.0 - visible[i] / 2.0)
            };
        }
    }
}

/// Aspect-fit scale: UI points (or any `bounds` unit) per pixel of `src`.
/// Deliberately upscales small sources — "Fit" must keep filling the window
/// on large displays (the original issue-76 complaint); callers that must not
/// upscale (thumbnails) cap the result at 1.0 themselves.
pub fn fit_scale(src: Vec2, bounds: Vec2) -> f32 {
    (bounds.x / src.x).min(bounds.y / src.y)
}

/// [`fit_scale`], with `bounds` inset by [`FIT_GUTTER`] on every side so the
/// fit image never touches the viewport edge. Degrades gracefully (rather
/// than inverting) when `bounds` is smaller than the gutter would allow.
pub fn fit_scale_gutter(src: Vec2, bounds: Vec2) -> f32 {
    let inset = (bounds - Vec2::splat(2.0 * FIT_GUTTER)).max(Vec2::splat(1.0));
    fit_scale(src, inset)
}

/// The centered aspect-fit rect for a `full`-pixel image in `viewport`,
/// gutter-inset — the same geometry the fit mode paints, for callers that
/// always show the whole frame (crop mode, the split before/after compare).
pub fn fit_rect(viewport: Rect, full: Vec2) -> Rect {
    Rect::from_center_size(
        viewport.center(),
        full * fit_scale_gutter(full, viewport.size()),
    )
}

#[cfg(test)]
mod tests {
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
    fn recenter_keeps_mode_and_level() {
        let mut z = painted();
        z.toggle(Some(pos2(10.0, 10.0)));
        z.recenter();
        assert!(!z.is_fit());
        assert!((z.percent().unwrap() - 100.0).abs() < 1e-3);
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
}
