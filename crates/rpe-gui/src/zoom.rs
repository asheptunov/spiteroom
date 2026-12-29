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

use egui::{emath::GuiRounding, Pos2, Rect, Vec2};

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

    /// Whether part of the photo is out of view, so there is somewhere to
    /// move to.
    pub fn overflows(&self) -> bool {
        self.zoomed
            && self.frame.is_some_and(|frame| {
                let size = self.rect_in(frame).size();
                size.x > frame.viewport.width() || size.y > frame.viewport.height()
            })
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
        self.display_rect(frame)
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

    /// The preview render downsample that keeps the current view sharp: the
    /// largest factor whose output still supplies ≥ 1 rendered pixel per
    /// device pixel. `None` before the first paint (caller falls back to a
    /// resolution cap).
    pub fn render_downsample(&self) -> Option<usize> {
        let scale = self.device_scale()?;
        Some((1.0 / scale).floor().max(1.0) as usize)
    }

    /// Visible output pixels at native resolution. Layout is in UI points,
    /// while the image rect already includes zoom and display scaling.
    pub(crate) fn visible_window(&self) -> Option<(rpe_core::render::viewport::Window, Vec2)> {
        if !self.zoomed || self.render_downsample() != Some(1) {
            return None;
        }
        let frame = self.frame?;
        let rect = self.display_rect(frame);
        let visible = rect.intersect(frame.viewport);
        if !visible.is_positive() {
            return None;
        }
        let scale = frame.full / rect.size();
        let start = (visible.min - rect.min) * scale;
        let end = (visible.max - rect.min) * scale;
        let x = start.x.floor() as usize;
        let y = start.y.floor() as usize;
        let w = (end.x.ceil().min(frame.full.x) as usize).checked_sub(x)?;
        let h = (end.y.ceil().min(frame.full.y) as usize).checked_sub(y)?;
        Some(((x, y, w, h), frame.full))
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

    /// At 1:1 egui can round opposite half-pixel edges away from zero and
    /// stretch a native tile by one pixel. Align the shared photo origin for
    /// painting, picking and tile requests. Keep the pan and zoom anchor continuous.
    fn display_rect(&self, frame: Frame) -> Rect {
        let rect = self.rect_in(frame);
        // A keyboard step out and back through a fractional display scale
        // can return one floating-point step short of 1.0.
        if self.zoomed && (self.level - 1.0).abs() <= f32::EPSILON {
            Rect::from_min_size(rect.min.round_to_pixels(frame.ppp), frame.full / frame.ppp)
        } else {
            rect
        }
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
#[path = "zoom_tests.rs"]
mod tests;
