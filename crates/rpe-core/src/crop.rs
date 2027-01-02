//! Develop crop constraints in normalized coordinates of the oriented full frame.

use crate::{Crop, ImageMetadata, Orientation};

#[path = "crop_handles.rs"]
mod handles;
pub use handles::{apply_drag, apply_drag_ratio, drag, flip_crossed, Handle};

/// Straighten range, degrees either side of level (Lightroom's crop-mode
/// limit; anything past 45° is better expressed as a 90° orientation turn).
pub const MAX_STRAIGHTEN: f32 = 45.0;

/// Smallest crop extent, as a fraction of the image, so a rect can't collapse
/// to nothing (or invert) under an aggressive drag.
pub const MIN_CROP: f32 = 0.05;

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
/// clamp for a move; with a straighten
/// angle the footprint is wider than the rect, so the clamp engages sooner.
pub fn move_clamped(mut crop: Crop, dx: f32, dy: f32, img_aspect: f32) -> Crop {
    let (ex, ey) = rotated_half_extents(crop.width, crop.height, crop.angle, img_aspect);
    let cx = (crop.x + crop.width / 2.0 + dx).clamp(ex, (1.0 - ex).max(ex));
    let cy = (crop.y + crop.height / 2.0 + dy).clamp(ey, (1.0 - ey).max(ey));
    crop.x = cx - crop.width / 2.0;
    crop.y = cy - crop.height / 2.0;
    crop
}

/// Full image dimensions before cropping, after the camera and user rotations.
pub fn oriented_size(meta: &ImageMetadata, orientation: Option<Orientation>) -> (u32, u32) {
    let (w, h) = [meta.crop_area, meta.active_area]
        .into_iter()
        .flatten()
        .find(|&[x, y, w, h]| {
            w > 0
                && h > 0
                && x.saturating_add(w) <= meta.width
                && y.saturating_add(h) <= meta.height
        })
        .map(|[_, _, w, h]| (w, h))
        .unwrap_or((meta.width, meta.height));
    if meta
        .orientation
        .then(orientation.unwrap_or_default())
        .swaps_dimensions()
    {
        (h, w)
    } else {
        (w, h)
    }
}

#[cfg(test)]
#[path = "crop_tests.rs"]
mod tests;
