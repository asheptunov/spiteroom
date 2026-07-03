//! Crop-mode overlay: the geometry of the draggable crop rectangle and how a
//! pointer drag reshapes it. Coordinates are normalized [0,1] relative to the
//! *oriented* preview image (the same space `rpe_core::Crop` lives in), so the
//! rect maps straight onto the full-frame preview the develop view draws while
//! crop mode is active.
//!
//! These are stateless operations over a [`Crop`] and the on-screen image rect
//! (handle hit-testing, drag application with bounds/min-size clamping,
//! painting) — free of any `RpeApp`/session state, so they unit-test in
//! isolation. The develop view owns the crop-mode state and wires them to egui
//! input.

use eframe::egui;
use rpe_core::Crop;

/// Smallest crop extent, as a fraction of the image, so a rect can't collapse
/// to nothing (or invert) under an aggressive drag.
pub const MIN_CROP: f32 = 0.05;

/// Pointer grab distance for a handle, in screen pixels. Generous on purpose:
/// a corner grabs within this radius of the corner point, and an edge grabs
/// within this perpendicular distance anywhere along its length.
pub const HANDLE_HIT_RADIUS: f32 = 16.0;

/// Side length of a drawn handle marker, in screen pixels.
pub const HANDLE_DRAW_SIZE: f32 = 9.0;

/// Which part of the crop rectangle a drag manipulates. The eight resize
/// handles move one or two edges; [`Handle::Move`] slides the whole rect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Top,
    Bottom,
    Left,
    Right,
    Move,
}

impl Handle {
    /// The eight resize handles, corners first so hit-testing prefers a corner
    /// over the edge it overlaps.
    pub const RESIZE: [Handle; 8] = [
        Handle::TopLeft,
        Handle::TopRight,
        Handle::BottomLeft,
        Handle::BottomRight,
        Handle::Top,
        Handle::Bottom,
        Handle::Left,
        Handle::Right,
    ];

    /// Normalized anchor point (nx, ny) of this handle on `crop`. Meaningless
    /// for [`Handle::Move`], which returns the rect center.
    pub fn anchor(self, crop: &Crop) -> (f32, f32) {
        let (x, y, w, h) = (crop.x, crop.y, crop.width, crop.height);
        match self {
            Handle::TopLeft => (x, y),
            Handle::Top => (x + w / 2.0, y),
            Handle::TopRight => (x + w, y),
            Handle::Left => (x, y + h / 2.0),
            Handle::Right => (x + w, y + h / 2.0),
            Handle::BottomLeft => (x, y + h),
            Handle::Bottom => (x + w / 2.0, y + h),
            Handle::BottomRight => (x + w, y + h),
            Handle::Move => (x + w / 2.0, y + h / 2.0),
        }
    }

    fn moves_left(self) -> bool {
        matches!(self, Handle::TopLeft | Handle::Left | Handle::BottomLeft)
    }
    fn moves_right(self) -> bool {
        matches!(self, Handle::TopRight | Handle::Right | Handle::BottomRight)
    }
    fn moves_top(self) -> bool {
        matches!(self, Handle::TopLeft | Handle::Top | Handle::TopRight)
    }
    fn moves_bottom(self) -> bool {
        matches!(
            self,
            Handle::BottomLeft | Handle::Bottom | Handle::BottomRight
        )
    }
}

/// Apply a normalized drag delta `(dx, dy)` to `crop` for `handle`. Resize
/// handles move their edge(s), clamped to the [0,1] image bounds and a
/// [`MIN_CROP`] minimum extent; [`Handle::Move`] translates the rect, clamped
/// so it stays fully inside the image. `angle` is preserved untouched.
pub fn apply_drag(mut crop: Crop, handle: Handle, dx: f32, dy: f32) -> Crop {
    if handle == Handle::Move {
        crop.x = (crop.x + dx).clamp(0.0, 1.0 - crop.width);
        crop.y = (crop.y + dy).clamp(0.0, 1.0 - crop.height);
        return crop;
    }

    let mut left = crop.x;
    let mut top = crop.y;
    let mut right = crop.x + crop.width;
    let mut bottom = crop.y + crop.height;

    // No handle moves opposing edges, so each clamp reads the (unchanged)
    // opposite edge as its limit.
    if handle.moves_left() {
        left = (left + dx).clamp(0.0, right - MIN_CROP);
    }
    if handle.moves_right() {
        right = (right + dx).clamp(left + MIN_CROP, 1.0);
    }
    if handle.moves_top() {
        top = (top + dy).clamp(0.0, bottom - MIN_CROP);
    }
    if handle.moves_bottom() {
        bottom = (bottom + dy).clamp(top + MIN_CROP, 1.0);
    }

    crop.x = left;
    crop.y = top;
    crop.width = right - left;
    crop.height = bottom - top;
    crop
}

/// The mouse cursor that signals what a handle does.
pub fn cursor_for(handle: Handle) -> egui::CursorIcon {
    use egui::CursorIcon as C;
    match handle {
        Handle::TopLeft | Handle::BottomRight => C::ResizeNwSe,
        Handle::TopRight | Handle::BottomLeft => C::ResizeNeSw,
        Handle::Top | Handle::Bottom => C::ResizeVertical,
        Handle::Left | Handle::Right => C::ResizeHorizontal,
        Handle::Move => C::Grab,
    }
}

/// Screen-space position of a normalized point within `img` (the on-screen
/// rect of the full-frame preview).
pub fn to_screen(img: egui::Rect, nx: f32, ny: f32) -> egui::Pos2 {
    img.lerp_inside(egui::vec2(nx, ny))
}

/// The crop rectangle in screen space.
pub fn crop_screen_rect(img: egui::Rect, crop: &Crop) -> egui::Rect {
    egui::Rect::from_min_max(
        to_screen(img, crop.x, crop.y),
        to_screen(img, crop.x + crop.width, crop.y + crop.height),
    )
}

/// Pick the handle a press at `pointer` grabs. A **corner** wins within
/// [`HANDLE_HIT_RADIUS`] of the corner point (checked first, so it takes
/// priority in the shared zone); an **edge** grabs within that perpendicular
/// distance anywhere along its length — not just at the drawn midpoint marker,
/// so the whole side is draggable. Otherwise [`Handle::Move`] inside the crop,
/// or `None` on the dimmed margin.
pub fn pick_handle(img: egui::Rect, crop: &Crop, pointer: egui::Pos2) -> Option<Handle> {
    let r = crop_screen_rect(img, crop);
    const R: f32 = HANDLE_HIT_RADIUS;

    // Corners (point distance), nearest wins.
    let corners = [
        (Handle::TopLeft, r.left_top()),
        (Handle::TopRight, r.right_top()),
        (Handle::BottomLeft, r.left_bottom()),
        (Handle::BottomRight, r.right_bottom()),
    ];
    let corner = corners
        .into_iter()
        .map(|(h, p)| (h, p.distance(pointer)))
        .filter(|(_, d)| *d <= R)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((h, _)) = corner {
        return Some(h);
    }

    // Edges: near the edge line and within the rect's span on the other axis
    // (the corners cover the ends).
    let along_y = (r.top()..=r.bottom()).contains(&pointer.y);
    let along_x = (r.left()..=r.right()).contains(&pointer.x);
    if along_y && (pointer.x - r.left()).abs() <= R {
        return Some(Handle::Left);
    }
    if along_y && (pointer.x - r.right()).abs() <= R {
        return Some(Handle::Right);
    }
    if along_x && (pointer.y - r.top()).abs() <= R {
        return Some(Handle::Top);
    }
    if along_x && (pointer.y - r.bottom()).abs() <= R {
        return Some(Handle::Bottom);
    }

    r.contains(pointer).then_some(Handle::Move)
}

/// Paint the crop overlay: dim the margin outside the crop, outline the crop,
/// draw a rule-of-thirds grid inside it, and mark the eight resize handles.
pub fn paint(painter: &egui::Painter, img: egui::Rect, crop: &Crop) {
    let r = crop_screen_rect(img, crop);
    let dim = egui::Color32::from_black_alpha(120);

    // Four bands covering img \ crop.
    for band in [
        egui::Rect::from_min_max(img.left_top(), egui::pos2(img.right(), r.top())),
        egui::Rect::from_min_max(egui::pos2(img.left(), r.bottom()), img.right_bottom()),
        egui::Rect::from_min_max(
            egui::pos2(img.left(), r.top()),
            egui::pos2(r.left(), r.bottom()),
        ),
        egui::Rect::from_min_max(
            egui::pos2(r.right(), r.top()),
            egui::pos2(img.right(), r.bottom()),
        ),
    ] {
        if band.is_positive() {
            painter.rect_filled(band, 0.0, dim);
        }
    }

    // Thirds grid.
    let grid = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(90));
    for i in 1..=2 {
        let f = i as f32 / 3.0;
        let x = r.left() + f * r.width();
        let y = r.top() + f * r.height();
        painter.line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.bottom())], grid);
        painter.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], grid);
    }

    // Crop outline.
    painter.rect_stroke(
        r,
        0.0,
        egui::Stroke::new(1.5, egui::Color32::WHITE),
        egui::StrokeKind::Inside,
    );

    // Handle markers.
    for h in Handle::RESIZE {
        let (nx, ny) = h.anchor(crop);
        let c = to_screen(img, nx, ny);
        painter.rect_filled(
            egui::Rect::from_center_size(c, egui::vec2(HANDLE_DRAW_SIZE, HANDLE_DRAW_SIZE)),
            1.0,
            egui::Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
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
        let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let c = crop(0.2, 0.2, 0.6, 0.6); // screen rect (20,20)-(80,80)
                                          // Near the top-left corner handle at (20,20).
        assert_eq!(
            pick_handle(img, &c, egui::pos2(22.0, 23.0)),
            Some(Handle::TopLeft)
        );
        // Interior → Move.
        assert_eq!(
            pick_handle(img, &c, egui::pos2(50.0, 50.0)),
            Some(Handle::Move)
        );
        // On the dimmed margin → nothing.
        assert_eq!(pick_handle(img, &c, egui::pos2(5.0, 5.0)), None);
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

    #[test]
    fn to_screen_maps_corners() {
        let img = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
        assert_eq!(to_screen(img, 0.0, 0.0), egui::pos2(10.0, 20.0));
        assert_eq!(to_screen(img, 1.0, 1.0), egui::pos2(210.0, 120.0));
        let r = crop_screen_rect(img, &crop(0.5, 0.0, 0.5, 1.0));
        assert_eq!(r.min, egui::pos2(110.0, 20.0));
        assert_eq!(r.max, egui::pos2(210.0, 120.0));
    }
}
