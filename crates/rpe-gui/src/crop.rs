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

/// A crop aspect-ratio constraint the resize handles honor when the crop is
/// locked, expressed as a width:height *pixel* ratio. The normalized rect that
/// realizes it depends on the image's own pixel aspect: a normalized rect of
/// width/height ratio `k` has pixel aspect `k * img_aspect`, so the normalized
/// ratio that yields a given pixel ratio is `pixel / img_aspect` (see
/// [`AspectRatio::normalized`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AspectRatio {
    /// The image's own aspect — a crop that keeps the frame's shape.
    Original,
    /// The image's aspect flipped to its reciprocal — a landscape frame's
    /// portrait counterpart. Reached by flipping `Original`; not a preset.
    OriginalFlipped,
    /// A fixed width:height pixel ratio, e.g. `Ratio(4, 3)`.
    Ratio(u32, u32),
}

impl AspectRatio {
    /// Presets offered in the ratio picker (free-form is the *absence* of a
    /// lock, handled by the caller, so it isn't listed here).
    pub const PRESETS: [AspectRatio; 6] = [
        AspectRatio::Original,
        AspectRatio::Ratio(1, 1),
        AspectRatio::Ratio(5, 4),
        AspectRatio::Ratio(4, 3),
        AspectRatio::Ratio(3, 2),
        AspectRatio::Ratio(16, 9),
    ];

    /// Width:height as a pixel ratio. `Original` resolves to `img_aspect`
    /// (image width / height in pixels), `OriginalFlipped` to its reciprocal.
    pub fn pixel_ratio(self, img_aspect: f32) -> f32 {
        match self {
            AspectRatio::Original => img_aspect,
            AspectRatio::OriginalFlipped => 1.0 / img_aspect,
            AspectRatio::Ratio(w, h) => w as f32 / h as f32,
        }
    }

    /// The width/height ratio of the *normalized* crop rect that yields this
    /// pixel ratio on an image of aspect `img_aspect`.
    pub fn normalized(self, img_aspect: f32) -> f32 {
        self.pixel_ratio(img_aspect) / img_aspect
    }

    /// Orientation-swapped ratio: `4:3` → `3:4`, `Original` ↔
    /// `OriginalFlipped`. Square ratios are their own flip.
    pub fn flipped(self) -> AspectRatio {
        match self {
            AspectRatio::Original => AspectRatio::OriginalFlipped,
            AspectRatio::OriginalFlipped => AspectRatio::Original,
            AspectRatio::Ratio(w, h) => AspectRatio::Ratio(h, w),
        }
    }

    /// Whether flipping this ratio can change anything. Square presets can't;
    /// `Original` can (Lightroom flips it too — a no-op only if the image
    /// itself is square).
    pub fn is_flippable(self) -> bool {
        !matches!(self, AspectRatio::Ratio(w, h) if w == h)
    }

    /// Short label for the picker, e.g. `Original`, `1:1`, `16:9`.
    pub fn label(self) -> String {
        match self {
            AspectRatio::Original => "Original".to_string(),
            AspectRatio::OriginalFlipped => "Original (flipped)".to_string(),
            AspectRatio::Ratio(w, h) => format!("{w}:{h}"),
        }
    }
}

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

/// Reshape `crop` to the normalized width/height ratio `k`, holding its center
/// and shrinking the longer axis so the result stays within the old rect (and
/// thus within the image). Used when a ratio lock is first applied.
pub fn fit_ratio(mut crop: Crop, k: f32) -> Crop {
    let cx = crop.x + crop.width / 2.0;
    let cy = crop.y + crop.height / 2.0;
    let (mut w, mut h) = (crop.width, crop.height);
    if w / h > k {
        w = k * h; // too wide → trim width
    } else {
        h = w / k; // too tall → trim height
    }
    crop.width = w.max(MIN_CROP);
    crop.height = h.max(MIN_CROP);
    crop.x = cx - crop.width / 2.0;
    crop.y = cy - crop.height / 2.0;
    crop
}

/// Flip `crop` to the reciprocal pixel aspect by swapping its pixel extents
/// about its center (normalized: `w' = h / img_aspect`, `h' = w * img_aspect`),
/// shrinking uniformly only if the swapped rect overflows the frame. Unlike
/// [`fit_ratio`], a flip-flip round trip restores the original rect, so
/// repeated flips don't ratchet the crop smaller.
pub fn flip_fit(mut crop: Crop, img_aspect: f32) -> Crop {
    let cx = crop.x + crop.width / 2.0;
    let cy = crop.y + crop.height / 2.0;
    let w = crop.height / img_aspect;
    let h = crop.width * img_aspect;
    let scale = (1.0 / w).min(1.0 / h).min(1.0);
    crop.width = (w * scale).max(MIN_CROP);
    crop.height = (h * scale).max(MIN_CROP);
    crop.x = (cx - crop.width / 2.0).clamp(0.0, 1.0 - crop.width);
    crop.y = (cy - crop.height / 2.0).clamp(0.0, 1.0 - crop.height);
    crop
}

/// Like [`apply_drag`], but constrains the crop to the normalized width/height
/// ratio `k`. A corner keeps the opposite corner anchored and slides the
/// dragged corner along the ratio line; an edge grows the perpendicular
/// dimension symmetrically about the crop's center. [`Handle::Move`] still just
/// translates. Result clamped to the image bounds and [`MIN_CROP`], ratio held.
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
const FLIP_GRACE: f32 = 1.2;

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
