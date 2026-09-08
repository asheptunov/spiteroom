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

/// How a ratio constraint reshapes an *edge* drag — the one place the padlock
/// and the Shift constraint want different geometry. Corners are unaffected:
/// both anchor the opposite corner.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EdgeMode {
    /// The perpendicular axis grows symmetrically about the crop's center, so
    /// both perpendicular edges move. The aspect-ratio padlock's behavior.
    Centered,
    /// The perpendicular axis grows from the crop's leading edge, holding the
    /// opposite one still. Lightroom's edge feel, used by the Shift
    /// constraint, where the rect the user is holding should not creep out
    /// from under the side they are not dragging.
    Anchored,
}

/// A ratio constraint in force for one drag: the normalized width/height ratio
/// to hold, and how an edge drag should honor it. Paired in one value so a
/// call site cannot pass a ratio with the wrong [`EdgeMode`] — the padlock is
/// always [`EdgeMode::Centered`] and the Shift constraint always
/// [`EdgeMode::Anchored`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RatioLock {
    pub k: f32,
    pub edge: EdgeMode,
}

impl RatioLock {
    /// The aspect-ratio padlock: a preset ratio, edges centered.
    pub fn padlock(k: f32) -> Self {
        Self {
            k,
            edge: EdgeMode::Centered,
        }
    }

    /// The Shift constraint: the crop's own ratio, edges anchored.
    pub fn constrained(k: f32) -> Self {
        Self {
            k,
            edge: EdgeMode::Anchored,
        }
    }
}

/// Like [`apply_drag`], but constrains the crop to the normalized width/height
/// ratio `k`. A corner keeps the opposite corner anchored and slides the
/// dragged corner along the ratio line; an edge grows the perpendicular
/// dimension per `edge`. [`Handle::Move`] still just translates. Result clamped
/// to the image bounds and [`MIN_CROP`], ratio held.
pub fn apply_drag_ratio(
    crop: Crop,
    handle: Handle,
    dx: f32,
    dy: f32,
    k: f32,
    edge: EdgeMode,
) -> Crop {
    if handle == Handle::Move {
        return apply_drag(crop, handle, dx, dy);
    }
    if handle.is_corner() {
        corner_ratio(crop, handle, dx, dy, k)
    } else {
        match edge {
            EdgeMode::Centered => edge_ratio(crop, handle, dx, dy, k),
            EdgeMode::Anchored => edge_ratio_anchored(crop, handle, dx, dy, k),
        }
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

/// Ratio-locked edge resize that anchors the *opposite* edge on both axes: the
/// dragged edge's axis follows the pointer (its far edge fixed, as in
/// [`edge_ratio`]) and the perpendicular axis grows from the crop's leading
/// edge — top for a Left/Right drag, left for a Top/Bottom one — rather than
/// about the center. See [`EdgeMode::Anchored`].
///
/// The perpendicular extent is bounded by the room between that anchored edge
/// and the image bound; when that bites, the *driven* axis is back-solved from
/// the clamped one so `k` still holds exactly rather than being silently
/// broken by the clamp.
fn edge_ratio_anchored(mut crop: Crop, handle: Handle, dx: f32, dy: f32, k: f32) -> Crop {
    let left = crop.x;
    let right = crop.x + crop.width;
    let top = crop.y;
    let bottom = crop.y + crop.height;
    match handle {
        Handle::Left | Handle::Right => {
            let driven = if handle == Handle::Left {
                (right - (left + dx)).clamp(MIN_CROP, right)
            } else {
                ((right + dx) - left).clamp(MIN_CROP, 1.0 - left)
            };
            // Height hangs off the anchored top edge, so it can only reach the
            // bottom of the image.
            let h = (driven / k).min(1.0 - top).max(MIN_CROP);
            // Back-solve so a clamped height doesn't leave `w` off-ratio.
            let w = k * h;
            crop.x = if handle == Handle::Left {
                right - w
            } else {
                left
            };
            crop.width = w;
            crop.y = top;
            crop.height = h;
        }
        Handle::Top | Handle::Bottom => {
            let driven = if handle == Handle::Top {
                (bottom - (top + dy)).clamp(MIN_CROP, bottom)
            } else {
                ((bottom + dy) - top).clamp(MIN_CROP, 1.0 - top)
            };
            let w = (driven * k).min(1.0 - left).max(MIN_CROP);
            let h = w / k;
            crop.y = if handle == Handle::Top {
                bottom - h
            } else {
                top
            };
            crop.height = h;
            crop.x = left;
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

/// Whether [`move_clamped`] has any room to move `crop` on either axis. A
/// full-frame crop's footprint fills the image, so its clamp pins the center
/// and every move is a no-op — the caller drags the view instead, rather than
/// offering a grab cursor for a gesture that cannot do anything (#417).
pub fn can_move(crop: &Crop, img_aspect: f32) -> bool {
    let (ex, ey) = rotated_half_extents(crop.width, crop.height, crop.angle, img_aspect);
    const EPS: f32 = 1e-4;
    ex < 0.5 - EPS || ey < 0.5 - EPS
}

/// Apply a pointer drag to `crop` for `handle`, honoring every constraint at
/// once: the optional normalized ratio lock `k`, the axis-aligned image
/// bounds, and — when a straighten angle is set — the rotated-footprint
/// invariant. [`Handle::Move`] translates with the footprint-aware clamp.
/// Resize handles take the full delta if the result's footprint fits, else
/// each axis alone, so a corner drag slides along the rotated bound rather
/// than sticking (at zero angle the first candidate always fits, so this is
/// exactly [`apply_drag`] / [`apply_drag_ratio`]).
pub fn drag(
    crop: Crop,
    handle: Handle,
    dx: f32,
    dy: f32,
    k: Option<RatioLock>,
    img_aspect: f32,
) -> Crop {
    if handle == Handle::Move {
        return move_clamped(crop, dx, dy, img_aspect);
    }
    let apply = |dx: f32, dy: f32| match k {
        Some(lock) => apply_drag_ratio(crop, handle, dx, dy, lock.k, lock.edge),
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
}

#[cfg(test)]
#[path = "crop_tests.rs"]
mod tests;
