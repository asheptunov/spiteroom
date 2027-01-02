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

pub use rpe_core::crop::{fit_angle, fit_ratio, flip_fit, move_clamped, AspectRatio};

/// Pointer grab distance for a handle, in screen pixels. Generous on purpose:
/// a corner grabs within this radius of the corner point, and an edge grabs
/// within this perpendicular distance anywhere along its length.
pub const HANDLE_HIT_RADIUS: f32 = 16.0;

/// Side length of a drawn handle marker, in screen pixels.
pub const HANDLE_DRAW_SIZE: f32 = 9.0;

#[cfg(test)]
pub use rpe_core::crop::{apply_drag, apply_drag_ratio, fits_rotated, MIN_CROP};
pub use rpe_core::crop::{drag, flip_crossed, Handle};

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
