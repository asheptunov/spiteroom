//! Crop-mode overlay: the geometry of the draggable crop rectangle, how a
//! pointer drag reshapes it, and the angle fitting that keeps the crop's
//! rotated footprint inside the frame. Coordinates are normalized [0,1]
//! relative to the *oriented* preview image (the same space `rpe_core::Crop`
//! lives in), so the rect maps straight onto the full-frame preview the
//! develop view draws while crop mode is active.
//!
//! These are stateless operations over a [`Crop`] and the on-screen image rect
//! (handle hit-testing, drag application with bounds/min-size clamping,
//! painting) — free of any `RpeApp`/session state, so they unit-test in
//! isolation. The develop view owns the crop-mode state and wires them to egui
//! input. Rotation — the rotate zone, the screen-angle math a straighten drag
//! tracks, and the cursor glyph — lives in [`crate::crop_rotate`].

use eframe::egui;
use rpe_core::Crop;

pub use rpe_core::crop::{
    fit_angle, fit_ratio, fits_rotated, flip_fit, move_clamped, AspectRatio, MIN_CROP,
};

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

    /// Whether this is one of the four corner handles (moves two edges).
    pub fn is_corner(self) -> bool {
        matches!(
            self,
            Handle::TopLeft | Handle::TopRight | Handle::BottomLeft | Handle::BottomRight
        )
    }

    /// The corner diagonally opposite a corner handle — the point that stays
    /// anchored during a ratio-locked corner drag. Non-corners return `Move`.
    fn opposite(self) -> Handle {
        match self {
            Handle::TopLeft => Handle::BottomRight,
            Handle::TopRight => Handle::BottomLeft,
            Handle::BottomLeft => Handle::TopRight,
            Handle::BottomRight => Handle::TopLeft,
            _ => Handle::Move,
        }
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

/// Like [`apply_drag`], but constrains the crop to the normalized width/height
/// ratio `k`. A corner keeps the opposite corner anchored and slides the
/// dragged corner along the ratio line; an edge holds its opposite edge and
/// grows the perpendicular dimension symmetrically about the crop's
/// centerline, so it scales toward that edge's midpoint rather than toward one
/// of its corners. [`Handle::Move`] still just translates. Result clamped to
/// the image bounds and [`MIN_CROP`], ratio held.
///
/// Shared verbatim by the aspect-ratio padlock and the Shift constraint
/// (#416): the two differ only in *where* `k` comes from — a preset versus the
/// crop's own live ratio — never in how the rect is reshaped.
pub fn apply_drag_ratio(crop: Crop, handle: Handle, dx: f32, dy: f32, k: f32) -> Crop {
    if handle == Handle::Move {
        return apply_drag(crop, handle, dx, dy);
    }
    if handle.is_corner() {
        corner_ratio(crop, handle, dx, dy, k)
    } else {
        edge_ratio(crop, handle, dx, dy, k)
    }
}

/// Ratio-locked corner resize: the opposite corner is fixed and the dragged
/// corner tracks the pointer along the `w = k*h` line, bounded by the room
/// between the anchor and the image edges.
fn corner_ratio(mut crop: Crop, handle: Handle, dx: f32, dy: f32, k: f32) -> Crop {
    let (ax, ay) = handle.opposite().anchor(&crop);
    let (mx, my) = handle.anchor(&crop);
    let tw = ((mx + dx) - ax).abs();
    let th = ((my + dy) - ay).abs();
    // Least-squares projection of (tw, th) onto the line w = k*h.
    let mut h = (k * tw + th) / (k * k + 1.0);
    // Corner handles only, so these classify the grow direction (`Left`/`Top`
    // are excluded by the `is_corner` gate in `apply_drag_ratio`).
    let grow_left = handle.moves_left();
    let grow_up = handle.moves_top();
    let room_w = if grow_left { ax } else { 1.0 - ax };
    let room_h = if grow_up { ay } else { 1.0 - ay };
    h = h.min(room_h).min(room_w / k).max(MIN_CROP);
    let w = k * h;
    let (left, right) = if grow_left {
        (ax - w, ax)
    } else {
        (ax, ax + w)
    };
    let (top, bottom) = if grow_up { (ay - h, ay) } else { (ay, ay + h) };
    crop.x = left;
    crop.y = top;
    crop.width = right - left;
    crop.height = bottom - top;
    crop
}

/// Ratio-locked edge resize: the dragged edge's axis is driven by the drag and
/// the perpendicular axis follows to hold the ratio, centered on the crop.
fn edge_ratio(mut crop: Crop, handle: Handle, dx: f32, dy: f32, k: f32) -> Crop {
    let left = crop.x;
    let right = crop.x + crop.width;
    let top = crop.y;
    let bottom = crop.y + crop.height;
    let cx = left + crop.width / 2.0;
    let cy = top + crop.height / 2.0;
    match handle {
        Handle::Left | Handle::Right => {
            let driven = if handle == Handle::Left {
                (right - (left + dx)).clamp(MIN_CROP, right)
            } else {
                ((right + dx) - left).clamp(MIN_CROP, 1.0 - left)
            };
            // Height grows symmetrically about cy, so it's bounded by that room.
            let room_h = 2.0 * cy.min(1.0 - cy);
            let h = (driven / k).min(room_h).max(MIN_CROP);
            let w = k * h;
            crop.x = if handle == Handle::Left {
                right - w
            } else {
                left
            };
            crop.width = w;
            crop.y = cy - h / 2.0;
            crop.height = h;
        }
        Handle::Top | Handle::Bottom => {
            let driven = if handle == Handle::Top {
                (bottom - (top + dy)).clamp(MIN_CROP, bottom)
            } else {
                ((bottom + dy) - top).clamp(MIN_CROP, 1.0 - top)
            };
            let room_w = 2.0 * cx.min(1.0 - cx);
            let w = (driven * k).min(room_w).max(MIN_CROP);
            let h = w / k;
            crop.y = if handle == Handle::Top {
                bottom - h
            } else {
                top
            };
            crop.height = h;
            crop.x = cx - w / 2.0;
            crop.width = w;
        }
        _ => {}
    }
    crop
}

/// Grace factor for drag-to-flip: the dragged corner must land past the
/// pixel-square diagonal by this factor before the ratio flips, giving the
/// boundary a dead zone instead of a hair trigger that oscillates under
/// pointer jitter.
const FLIP_GRACE: f32 = 1.12;

/// True if a corner drag by `(dx, dy)` pushes the dragged corner decisively
/// across the square (portrait↔landscape) diagonal through the anchor corner —
/// the gesture with which Lightroom flips a locked ratio to its reciprocal.
/// Extents are compared in pixel proportions (`img_aspect` scales normalized
/// x), and the crossing must exceed [`FLIP_GRACE`]. `pixel_ratio` is the
/// current locked ratio's width:height in pixels.
pub fn flip_crossed(
    crop: &Crop,
    handle: Handle,
    dx: f32,
    dy: f32,
    img_aspect: f32,
    pixel_ratio: f32,
) -> bool {
    if !handle.is_corner() {
        return false;
    }
    let (ax, ay) = handle.opposite().anchor(crop);
    let (mx, my) = handle.anchor(crop);
    let tw = ((mx + dx) - ax).abs() * img_aspect;
    let th = ((my + dy) - ay).abs();
    (pixel_ratio > 1.0 && th > tw * FLIP_GRACE) || (pixel_ratio < 1.0 && tw > th * FLIP_GRACE)
}

/// Apply a pointer drag to `crop` for `handle`, honoring every constraint at
/// once: the optional normalized ratio lock `k`, the axis-aligned image
/// bounds, and — when a straighten angle is set — the rotated-footprint
/// invariant. [`Handle::Move`] translates with the footprint-aware clamp.
/// Resize handles take the full delta if the result's footprint fits, else
/// each axis alone, so a corner drag slides along the rotated bound rather
/// than sticking (at zero angle the first candidate always fits, so this is
/// exactly [`apply_drag`] / [`apply_drag_ratio`]).
pub fn drag(crop: Crop, handle: Handle, dx: f32, dy: f32, k: Option<f32>, img_aspect: f32) -> Crop {
    if handle == Handle::Move {
        return move_clamped(crop, dx, dy, img_aspect);
    }
    let apply = |dx: f32, dy: f32| match k {
        Some(k) => apply_drag_ratio(crop, handle, dx, dy, k),
        None => apply_drag(crop, handle, dx, dy),
    };
    [(dx, dy), (dx, 0.0), (0.0, dy)]
        .into_iter()
        .map(|(dx, dy)| apply(dx, dy))
        .find(|c| fits_rotated(c, img_aspect))
        .unwrap_or(crop)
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
/// so the whole side is draggable. Otherwise [`Handle::Move`] anywhere in the
/// interior — the whole crop region drags (#417) — or `None` outside the rect.
/// Panning the view under the crop is the configured pan-drag hold
/// (`Action::PanDrag`, Space by default), checked by the caller before this.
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

/// Paint the crop overlay: dim everything in `bounds` outside the crop,
/// outline the crop, draw a grid inside it — rule-of-thirds normally, a fine
/// alignment grid while `straightening` so features can be lined up against
/// it — and mark the eight resize handles. `bounds` is the whole preview
/// area rather than just the image rect: a straightened preview is drawn
/// rotated on screen and pokes outside the image rect, so the dim must cover
/// the full panel.
pub fn paint(
    painter: &egui::Painter,
    img: egui::Rect,
    crop: &Crop,
    bounds: egui::Rect,
    straightening: bool,
    shade: bool,
) {
    let r = crop_screen_rect(img, crop);
    let dim = egui::Color32::from_black_alpha(120);
    let outer = bounds.union(img);

    // Four bands covering outer \ crop.
    for band in [
        egui::Rect::from_min_max(outer.left_top(), egui::pos2(outer.right(), r.top())),
        egui::Rect::from_min_max(egui::pos2(outer.left(), r.bottom()), outer.right_bottom()),
        egui::Rect::from_min_max(
            egui::pos2(outer.left(), r.top()),
            egui::pos2(r.left(), r.bottom()),
        ),
        egui::Rect::from_min_max(
            egui::pos2(r.right(), r.top()),
            egui::pos2(outer.right(), r.bottom()),
        ),
    ] {
        if shade && band.is_positive() {
            painter.rect_filled(band, 0.0, dim);
        }
    }

    // Grid: thirds normally; a dense grid during a straighten gesture.
    let (n, alpha) = if straightening { (10, 60) } else { (3, 90) };
    let grid = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(alpha));
    for i in 1..n {
        let f = i as f32 / n as f32;
        let x = r.left() + f * r.width();
        let y = r.top() + f * r.height();
        painter.line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.bottom())], grid);
        painter.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], grid);
    }

    // Crop outline.
    painter.rect_stroke(
        r,
        0.0,
        egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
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
#[path = "crop_tests.rs"]
mod tests;
