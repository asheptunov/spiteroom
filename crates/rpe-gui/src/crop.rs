//! Crop-mode overlay: the geometry of the draggable crop rectangle, how a
//! pointer drag reshapes it, and the straighten (rotation) math — angle
//! fitting so the crop's rotated footprint stays inside the frame, corner
//! rotate-zone hit-testing, and the ruler line's angle correction. Coordinates
//! are normalized [0,1] relative to the *oriented* preview image (the same
//! space `rpe_core::Crop` lives in), so the rect maps straight onto the
//! full-frame preview the develop view draws while crop mode is active.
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

/// Pointer grab distance for the move-anchor at the crop rect's center, in
/// screen pixels. Larger than [`HANDLE_DRAW_SIZE`] so the marker is easy to
/// grab; interior clicks outside this radius fall through to a view pan
/// instead of moving the rect (see [`pick_handle`]).
pub const MOVE_ANCHOR_HIT_RADIUS: f32 = 24.0;

/// Straighten range, degrees either side of level (Lightroom's crop-mode
/// limit; anything past 45° is better expressed as a 90° orientation turn).
pub const MAX_STRAIGHTEN: f32 = 45.0;

/// Outer reach of a corner rotate zone, in screen pixels: a press outside the
/// crop rect but within this distance of a corner starts a rotation drag.
/// Resize handles win the inner band (callers try [`pick_handle`] first).
pub const ROTATE_HIT_RADIUS: f32 = 40.0;

/// Minimum on-screen ruler-line length, in pixels, for a straighten line to
/// carry a readable direction; shorter lines are discarded as pointer noise.
pub const MIN_RULER_LEN: f32 = 8.0;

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

// ---- straighten (rotation) geometry -------------------------------------
//
// The engine samples the crop rect *rotated by `angle` about its own center*
// (see `rpe_core::geometry::apply_crop_straighten`), so that rotated footprint
// — not the stored axis-aligned rect — is what must stay inside the image for
// the crop to have no black corners. Rotation is physical (pixel space), so
// the image's pixel aspect enters every footprint computation.

/// Normalized half-extents `(ex, ey)` of the axis-aligned bounding box of the
/// crop footprint: the `width`×`height` rect rotated by `angle` degrees about
/// its center in pixel space, mapped back to normalized coordinates.
fn rotated_half_extents(width: f32, height: f32, angle: f32, img_aspect: f32) -> (f32, f32) {
    let (sin, cos) = angle.to_radians().sin_cos();
    let (sin, cos) = (sin.abs(), cos.abs());
    let hw = width * img_aspect / 2.0;
    let hh = height / 2.0;
    ((hw * cos + hh * sin) / img_aspect, hw * sin + hh * cos)
}

/// Whether `crop`'s rotated footprint lies inside the image frame — the
/// no-black-corners invariant every crop-mode mutation must preserve.
pub fn fits_rotated(crop: &Crop, img_aspect: f32) -> bool {
    let (ex, ey) = rotated_half_extents(crop.width, crop.height, crop.angle, img_aspect);
    let cx = crop.x + crop.width / 2.0;
    let cy = crop.y + crop.height / 2.0;
    const EPS: f32 = 1e-4;
    cx - ex >= -EPS && cx + ex <= 1.0 + EPS && cy - ey >= -EPS && cy + ey <= 1.0 + EPS
}

/// Largest same-shaped version of `base` whose footprint at `angle` fits the
/// frame, with `angle` stored on the result. The rect shrinks about its own
/// center as the angle grows; if that would push the smaller dimension below
/// [`MIN_CROP`] (a rect wedged near an edge), it stops shrinking there and
/// slides inward instead. It never grows beyond `base` — but because a rotate
/// gesture re-fits from the same `base` every frame, sweeping the angle back
/// toward level grows the rect back rather than ratcheting it smaller.
pub fn fit_angle(base: Crop, angle: f32, img_aspect: f32) -> Crop {
    let mut crop = base;
    crop.angle = angle;
    let (ex, ey) = rotated_half_extents(crop.width, crop.height, angle, img_aspect);
    let cx = crop.x + crop.width / 2.0;
    let cy = crop.y + crop.height / 2.0;
    // Largest scale that fits about the fixed center…
    let s_center = (cx / ex)
        .min((1.0 - cx) / ex)
        .min(cy / ey)
        .min((1.0 - cy) / ey);
    // …floored so the smaller dimension never drops below MIN_CROP…
    let s_floor = MIN_CROP / crop.width.min(crop.height);
    // …but never more than could fit anywhere in the frame, or than base.
    let s_max = (0.5 / ex).min(0.5 / ey);
    let s = s_center.max(s_floor).min(s_max).clamp(0.0, 1.0);
    crop.width *= s;
    crop.height *= s;
    let (ex, ey) = (ex * s, ey * s);
    let cx = cx.clamp(ex, (1.0 - ex).max(ex));
    let cy = cy.clamp(ey, (1.0 - ey).max(ey));
    crop.x = cx - crop.width / 2.0;
    crop.y = cy - crop.height / 2.0;
    crop
}

/// Translate `crop` by a normalized delta, clamped so its rotated footprint
/// stays inside the image. At zero angle this is exactly the axis-aligned
/// clamp [`apply_drag`] performs for [`Handle::Move`]; with a straighten
/// angle the footprint is wider than the rect, so the clamp engages sooner.
pub fn move_clamped(mut crop: Crop, dx: f32, dy: f32, img_aspect: f32) -> Crop {
    let (ex, ey) = rotated_half_extents(crop.width, crop.height, crop.angle, img_aspect);
    let cx = (crop.x + crop.width / 2.0 + dx).clamp(ex, (1.0 - ex).max(ex));
    let cy = (crop.y + crop.height / 2.0 + dy).clamp(ey, (1.0 - ey).max(ey));
    crop.x = cx - crop.width / 2.0;
    crop.y = cy - crop.height / 2.0;
    crop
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

/// True if a press at `pointer` lands in a corner rotate zone: outside the
/// crop rect but within [`ROTATE_HIT_RADIUS`] of one of its corners. Callers
/// try [`pick_handle`] first, so the resize handles own the inner band.
pub fn pick_rotate(img: egui::Rect, crop: &Crop, pointer: egui::Pos2) -> bool {
    let r = crop_screen_rect(img, crop);
    if r.contains(pointer) {
        return false;
    }
    [
        r.left_top(),
        r.right_top(),
        r.left_bottom(),
        r.right_bottom(),
    ]
    .into_iter()
    .any(|c| c.distance(pointer) <= ROTATE_HIT_RADIUS)
}

/// Screen angle of `p` about `center`, in degrees: 0° points right and
/// positive sweeps clockwise (y-down screen coordinates) — the same
/// clockwise-positive convention as `Crop.angle`.
pub fn pointer_angle(center: egui::Pos2, p: egui::Pos2) -> f32 {
    (p.y - center.y).atan2(p.x - center.x).to_degrees()
}

/// Shortest signed sweep from screen angle `from` to `to`, in (-180, 180].
pub fn angle_delta(from: f32, to: f32) -> f32 {
    let d = (to - from) % 360.0;
    if d > 180.0 {
        d - 360.0
    } else if d <= -180.0 {
        d + 360.0
    } else {
        d
    }
}

/// The straighten correction for a ruler line drawn from `a` to `b` on
/// screen: the amount to *add* to `Crop.angle` (degrees, clockwise-positive)
/// so the drawn feature becomes axis-aligned — horizontal or vertical,
/// whichever is nearer, so the deviation is always within ±45°. `None` when
/// the line is too short to read a direction from. Because the preview is
/// drawn rotated by the current angle, the correction is purely relative:
/// it composes with whatever straightening is already applied.
pub fn ruler_correction(a: egui::Pos2, b: egui::Pos2) -> Option<f32> {
    let v = b - a;
    if v.length() < MIN_RULER_LEN {
        return None;
    }
    let alpha = v.y.atan2(v.x).to_degrees();
    // Deviation from the nearest 90° multiple, in [-45, 45]. Rotating the
    // image by an extra δ sweeps the feature's screen angle by +δ, so the
    // correction that zeroes the deviation is its negation.
    let beta = alpha - 90.0 * (alpha / 90.0).round();
    Some(-beta)
}

/// Paint the rotate affordance at pointer `p`: a short arc curving about
/// `center` (the crop center) with an arrowhead at each end — Lightroom's
/// corner-rotate cursor. There is no OS rotate cursor, so the caller hides
/// the pointer ([`egui::CursorIcon::None`]) and this glyph stands in for it;
/// it's drawn white over a dark underlay so it reads against any image.
pub fn paint_rotate_cursor(painter: &egui::Painter, center: egui::Pos2, p: egui::Pos2) {
    let v = p - center;
    let radius = v.length();
    if radius < 1.0 {
        return;
    }
    // Arc through `p` on the circle about `center`, ~36px of arc length,
    // capped so a tight radius can't wrap it into a ring.
    let half = (18.0 / radius).min(0.6);
    let theta = v.y.atan2(v.x);
    const SEGMENTS: usize = 12;
    let arc: Vec<egui::Pos2> = (0..=SEGMENTS)
        .map(|i| {
            let a = theta - half + 2.0 * half * i as f32 / SEGMENTS as f32;
            center + radius * egui::vec2(a.cos(), a.sin())
        })
        .collect();
    // Arrowheads: wings sweep back from each tip along the arc's tangent.
    let wings = |tip_angle: f32, outward: f32| {
        let tip = center + radius * egui::vec2(tip_angle.cos(), tip_angle.sin());
        // Tangent pointing away from the arc, i.e. the arrow's direction.
        let t = outward * egui::vec2(-tip_angle.sin(), tip_angle.cos());
        let wing = |deg: f32| {
            let (sin, cos) = deg.to_radians().sin_cos();
            tip - 7.0 * egui::vec2(t.x * cos - t.y * sin, t.x * sin + t.y * cos)
        };
        [[tip, wing(25.0)], [tip, wing(-25.0)]]
    };
    let ends = [wings(theta - half, -1.0), wings(theta + half, 1.0)];

    // Dark underlay first, then the white glyph on top.
    for (width, color) in [
        (3.5_f32, egui::Color32::from_black_alpha(180)),
        (1.5_f32, egui::Color32::WHITE),
    ] {
        let stroke = egui::Stroke::new(width, color);
        painter.add(egui::Shape::line(arc.clone(), stroke));
        for end in ends {
            for seg in end {
                painter.line_segment(seg, stroke);
            }
        }
    }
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
/// so the whole side is draggable. Otherwise [`Handle::Move`] within
/// [`MOVE_ANCHOR_HIT_RADIUS`] of the rect's center — the move-anchor — or
/// `None` for the rest of the interior, which is pannable view, not a move
/// gesture.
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

    (r.center().distance(pointer) <= MOVE_ANCHOR_HIT_RADIUS).then_some(Handle::Move)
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
        if band.is_positive() {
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

    // Move-anchor marker: a small circle at the rect's center, marking the
    // one spot that grabs Handle::Move rather than panning the view.
    painter.circle_filled(
        r.center(),
        HANDLE_DRAW_SIZE / 2.0,
        egui::Color32::from_black_alpha(180),
    );
    painter.circle_stroke(
        r.center(),
        HANDLE_DRAW_SIZE / 2.0,
        egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
    );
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
        // A rect large enough that its interior has room clear of both the
        // corner/edge hit bands and the move-anchor's grace radius.
        let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 400.0));
        let c = crop(0.1, 0.1, 0.7, 0.7); // screen rect (40,40)-(320,320), center (180,180)
                                          // Near the top-left corner handle at (40,40).
        assert_eq!(
            pick_handle(img, &c, egui::pos2(42.0, 43.0)),
            Some(Handle::TopLeft)
        );
        // Center (the move-anchor) → Move.
        assert_eq!(
            pick_handle(img, &c, egui::pos2(180.0, 180.0)),
            Some(Handle::Move)
        );
        // Interior but off-center, clear of the move-anchor's grace radius →
        // nothing (falls through to a view pan, not a rect move).
        assert_eq!(pick_handle(img, &c, egui::pos2(100.0, 100.0)), None);
        // On the dimmed margin → nothing.
        assert_eq!(pick_handle(img, &c, egui::pos2(5.0, 5.0)), None);
    }

    #[test]
    fn move_anchor_grabbed_only_near_center() {
        let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 400.0));
        let c = crop(0.1, 0.1, 0.7, 0.7); // screen rect (40,40)-(320,320), center (180,180)
        assert_eq!(
            pick_handle(img, &c, egui::pos2(180.0, 180.0)),
            Some(Handle::Move)
        );
        assert_eq!(
            pick_handle(
                img,
                &c,
                egui::pos2(180.0 + MOVE_ANCHOR_HIT_RADIUS - 1.0, 180.0)
            ),
            Some(Handle::Move)
        );
        // Just outside the grace radius, still well inside the rect.
        assert_eq!(
            pick_handle(
                img,
                &c,
                egui::pos2(180.0 + MOVE_ANCHOR_HIT_RADIUS + 1.0, 180.0)
            ),
            None
        );
        assert_eq!(pick_handle(img, &c, egui::pos2(100.0, 100.0)), None);
    }

    #[test]
    fn corner_and_edge_still_win_over_move_anchor() {
        // A crop rect narrow enough that the move-anchor's grace radius
        // (centered at (50,35)) reaches all the way to the top and bottom
        // edges, but wide enough that a point on the top edge, off to the
        // side, clears both corners' HANDLE_HIT_RADIUS. Edge/corner must
        // still win over Move in the overlap.
        let img = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let c = crop(0.2, 0.25, 0.6, 0.2); // screen rect (20,25)-(80,45), center (50,35)
                                           // Top-left corner: within the corner radius (and also within the
                                           // move-anchor's grace radius from the center) — corner wins.
        assert_eq!(
            pick_handle(img, &c, egui::pos2(21.0, 26.0)),
            Some(Handle::TopLeft)
        );
        // On the top edge, far from either corner (50,25) but still within
        // MOVE_ANCHOR_HIT_RADIUS of the center (50,35) — edge wins over Move.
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
}
