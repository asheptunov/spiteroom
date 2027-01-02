//! Pure pixel-geometry transforms for the render pipeline's `CropAndGeometry`
//! stage. These operate on the *display-referred* RGBA buffer produced by the
//! earlier stages (so they're a straightforward geometric resample, with no
//! color-space concerns), and are deliberately decoupled from the rest of the
//! renderer so they can be unit-tested in isolation.
//!
//! The stage composes three operations, in order:
//!   1. **Orientation** — the effective rotate/mirror, i.e. the photo's EXIF
//!      orientation with the user's `orientation` override applied on top.
//!   2. **Straighten + crop** — rotate the framing by `Crop.angle` about the
//!      crop center and keep the normalized crop rectangle, resampled bilinearly.
//!
//! All buffers are row-major, 4 bytes/pixel (RGBA).

use rayon::prelude::*;

use crate::develop::Crop;
use crate::metadata::Orientation;

impl Orientation {
    /// Decompose into `(transpose, flip_x, flip_y)`: first optionally transpose
    /// (swap x/y, which swaps the dimensions), then optionally mirror within the
    /// resulting coordinate system. This is the canonical decomposition of the 8
    /// EXIF orientations and is what [`apply_orientation`] applies (and what
    /// the mask rasterizer inverts to keep strokes anchored to the oriented
    /// frame).
    pub(crate) fn decompose(self) -> (bool, bool, bool) {
        match self {
            Orientation::Normal => (false, false, false),
            Orientation::MirrorHorizontal => (false, true, false),
            Orientation::Rotate180 => (false, true, true),
            Orientation::MirrorVertical => (false, false, true),
            Orientation::MirrorHorizontalRotate270 => (true, false, false),
            Orientation::Rotate90 => (true, true, false),
            Orientation::MirrorHorizontalRotate90 => (true, true, true),
            Orientation::Rotate270 => (true, false, true),
        }
    }

    /// The orientation equivalent to applying `self`, then `next`, i.e. the
    /// single-step orientation whose pixel transform equals running
    /// [`apply_orientation`] with `self` followed by `next`. This is the
    /// standard multiplication table of the dihedral group of the square
    /// (the 8 EXIF orientations), generated from the [`Self::decompose`]
    /// semantics and checked exhaustively against [`apply_orientation`] by
    /// [`tests::then_matches_sequential_apply_for_all_64_pairs`].
    pub fn then(self, next: Orientation) -> Orientation {
        use Orientation::*;
        match (self, next) {
            (Normal, Normal) => Normal,
            (Normal, MirrorHorizontal) => MirrorHorizontal,
            (Normal, Rotate180) => Rotate180,
            (Normal, MirrorVertical) => MirrorVertical,
            (Normal, MirrorHorizontalRotate270) => MirrorHorizontalRotate270,
            (Normal, Rotate90) => Rotate90,
            (Normal, MirrorHorizontalRotate90) => MirrorHorizontalRotate90,
            (Normal, Rotate270) => Rotate270,
            (MirrorHorizontal, Normal) => MirrorHorizontal,
            (MirrorHorizontal, MirrorHorizontal) => Normal,
            (MirrorHorizontal, Rotate180) => MirrorVertical,
            (MirrorHorizontal, MirrorVertical) => Rotate180,
            (MirrorHorizontal, MirrorHorizontalRotate270) => Rotate270,
            (MirrorHorizontal, Rotate90) => MirrorHorizontalRotate90,
            (MirrorHorizontal, MirrorHorizontalRotate90) => Rotate90,
            (MirrorHorizontal, Rotate270) => MirrorHorizontalRotate270,
            (Rotate180, Normal) => Rotate180,
            (Rotate180, MirrorHorizontal) => MirrorVertical,
            (Rotate180, Rotate180) => Normal,
            (Rotate180, MirrorVertical) => MirrorHorizontal,
            (Rotate180, MirrorHorizontalRotate270) => MirrorHorizontalRotate90,
            (Rotate180, Rotate90) => Rotate270,
            (Rotate180, MirrorHorizontalRotate90) => MirrorHorizontalRotate270,
            (Rotate180, Rotate270) => Rotate90,
            (MirrorVertical, Normal) => MirrorVertical,
            (MirrorVertical, MirrorHorizontal) => Rotate180,
            (MirrorVertical, Rotate180) => MirrorHorizontal,
            (MirrorVertical, MirrorVertical) => Normal,
            (MirrorVertical, MirrorHorizontalRotate270) => Rotate90,
            (MirrorVertical, Rotate90) => MirrorHorizontalRotate270,
            (MirrorVertical, MirrorHorizontalRotate90) => Rotate270,
            (MirrorVertical, Rotate270) => MirrorHorizontalRotate90,
            (MirrorHorizontalRotate270, Normal) => MirrorHorizontalRotate270,
            (MirrorHorizontalRotate270, MirrorHorizontal) => Rotate90,
            (MirrorHorizontalRotate270, Rotate180) => MirrorHorizontalRotate90,
            (MirrorHorizontalRotate270, MirrorVertical) => Rotate270,
            (MirrorHorizontalRotate270, MirrorHorizontalRotate270) => Normal,
            (MirrorHorizontalRotate270, Rotate90) => MirrorHorizontal,
            (MirrorHorizontalRotate270, MirrorHorizontalRotate90) => Rotate180,
            (MirrorHorizontalRotate270, Rotate270) => MirrorVertical,
            (Rotate90, Normal) => Rotate90,
            (Rotate90, MirrorHorizontal) => MirrorHorizontalRotate270,
            (Rotate90, Rotate180) => Rotate270,
            (Rotate90, MirrorVertical) => MirrorHorizontalRotate90,
            (Rotate90, MirrorHorizontalRotate270) => MirrorVertical,
            (Rotate90, Rotate90) => Rotate180,
            (Rotate90, MirrorHorizontalRotate90) => MirrorHorizontal,
            (Rotate90, Rotate270) => Normal,
            (MirrorHorizontalRotate90, Normal) => MirrorHorizontalRotate90,
            (MirrorHorizontalRotate90, MirrorHorizontal) => Rotate270,
            (MirrorHorizontalRotate90, Rotate180) => MirrorHorizontalRotate270,
            (MirrorHorizontalRotate90, MirrorVertical) => Rotate90,
            (MirrorHorizontalRotate90, MirrorHorizontalRotate270) => Rotate180,
            (MirrorHorizontalRotate90, Rotate90) => MirrorVertical,
            (MirrorHorizontalRotate90, MirrorHorizontalRotate90) => Normal,
            (MirrorHorizontalRotate90, Rotate270) => MirrorHorizontal,
            (Rotate270, Normal) => Rotate270,
            (Rotate270, MirrorHorizontal) => MirrorHorizontalRotate90,
            (Rotate270, Rotate180) => Rotate90,
            (Rotate270, MirrorVertical) => MirrorHorizontalRotate270,
            (Rotate270, MirrorHorizontalRotate270) => MirrorHorizontal,
            (Rotate270, Rotate90) => Normal,
            (Rotate270, MirrorHorizontalRotate90) => MirrorVertical,
            (Rotate270, Rotate270) => Rotate180,
        }
    }
}

/// Apply an orientation to an RGBA buffer, returning the transformed buffer and
/// its (possibly swapped) dimensions. `Orientation::Normal` is a cheap clone.
pub fn apply_orientation(
    rgba: &[u8],
    width: usize,
    height: usize,
    orientation: Orientation,
) -> (Vec<u8>, usize, usize) {
    debug_assert_eq!(rgba.len(), width * height * 4);
    let (transpose, flip_x, flip_y) = orientation.decompose();
    let (out_w, out_h) = if transpose {
        (height, width)
    } else {
        (width, height)
    };

    let mut out = vec![0u8; out_w * out_h * 4];
    for sy in 0..height {
        for sx in 0..width {
            // Transpose maps (sx, sy) -> (sy, sx) into the swapped frame.
            let (mut tx, mut ty) = if transpose { (sy, sx) } else { (sx, sy) };
            if flip_x {
                tx = out_w - 1 - tx;
            }
            if flip_y {
                ty = out_h - 1 - ty;
            }
            let s = (sy * width + sx) * 4;
            let d = (ty * out_w + tx) * 4;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    (out, out_w, out_h)
}

/// Apply an orientation to a row-major scalar buffer. This is the coverage
/// counterpart of [`apply_orientation`]: it uses the same pixel mapping without
/// quantizing mask weights through RGBA8.
pub fn apply_orientation_scalar(
    values: &[f32],
    width: usize,
    height: usize,
    orientation: Orientation,
) -> (Vec<f32>, usize, usize) {
    apply_orientation_plane(values, width, height, orientation)
}

/// Exact D4 transform of a single-channel pixel plane, including stored u8 masks.
pub(crate) fn apply_orientation_plane<T: Copy + Default>(
    values: &[T],
    width: usize,
    height: usize,
    orientation: Orientation,
) -> (Vec<T>, usize, usize) {
    debug_assert_eq!(values.len(), width * height);
    let (transpose, flip_x, flip_y) = orientation.decompose();
    let (out_w, out_h) = if transpose {
        (height, width)
    } else {
        (width, height)
    };

    let mut out = vec![T::default(); out_w * out_h];
    for sy in 0..height {
        for sx in 0..width {
            let (mut tx, mut ty) = if transpose { (sy, sx) } else { (sx, sy) };
            if flip_x {
                tx = out_w - 1 - tx;
            }
            if flip_y {
                ty = out_h - 1 - ty;
            }
            out[ty * out_w + tx] = values[sy * width + sx];
        }
    }
    (out, out_w, out_h)
}

/// Exact final pixel dimensions of an already-oriented image and its crop.
pub fn crop_output_size(width: usize, height: usize, crop: Option<&Crop>) -> (usize, usize) {
    crop.filter(|crop| !crop.is_full_frame())
        .map_or((width, height), |crop| {
            CropSampler::new(width, height, crop).size
        })
}

/// Shared output-pixel mapping. Evaluate at global pixel centers even
/// when rendering a small window so subpixel rounding matches export.
pub(crate) struct CropSampler {
    pub size: (usize, usize),
    center: (f32, f32),
    rotation: (f32, f32),
}

impl CropSampler {
    pub fn new(width: usize, height: usize, crop: &Crop) -> Self {
        let (w, h) = (width as f32, height as f32);
        let crop_w = (crop.width * w).max(1.);
        let crop_h = (crop.height * h).max(1.);
        Self {
            size: (crop_w.round() as usize, crop_h.round() as usize),
            center: (crop.x * w + crop_w / 2., crop.y * h + crop_h / 2.),
            rotation: crop.angle.to_radians().sin_cos(),
        }
    }

    #[inline]
    pub fn source(&self, x: usize, y: usize) -> (f32, f32) {
        let (sin, cos) = self.rotation;
        let dx = x as f32 + 0.5 - self.size.0 as f32 / 2.;
        let dy = y as f32 + 0.5 - self.size.1 as f32 / 2.;
        // R(-angle) rotates the framing clockwise for positive angles.
        let sx = self.center.0 + (cos * dx + sin * dy);
        let sy = self.center.1 + (-sin * dx + cos * dy);
        (sx - 0.5, sy - 0.5)
    }
}

/// Apply the crop rectangle and straighten angle, returning the cropped buffer
/// and its dimensions. The crop is interpreted in normalized `[0,1]` coordinates
/// of the (already oriented) input; `angle` rotates the framing about the crop
/// center, positive = clockwise. Samples are taken bilinearly with edge clamping;
/// a zero-angle crop on integer bounds is effectively lossless.
pub fn apply_crop_straighten(
    rgba: &[u8],
    width: usize,
    height: usize,
    crop: &Crop,
) -> (Vec<u8>, usize, usize) {
    debug_assert_eq!(rgba.len(), width * height * 4);
    let sampler = CropSampler::new(width, height, crop);
    let (out_w, out_h) = sampler.size;
    let mut out = vec![0u8; out_w * out_h * 4];
    out.par_chunks_mut(out_w * 4)
        .enumerate()
        .for_each(|(oy, row)| {
            for ox in 0..out_w {
                let (fx, fy) = sampler.source(ox, oy);
                let px = sample_bilinear(rgba, width, height, fx, fy);
                row[ox * 4..ox * 4 + 4].copy_from_slice(&px);
            }
        });
    (out, out_w, out_h)
}

/// Apply crop and straighten to a row-major scalar buffer. Coordinates and
/// bilinear sampling match [`apply_crop_straighten`] exactly, preserving
/// unquantized coverage for mask overlays.
pub fn apply_crop_straighten_scalar(
    values: &[f32],
    width: usize,
    height: usize,
    crop: &Crop,
) -> (Vec<f32>, usize, usize) {
    debug_assert_eq!(values.len(), width * height);
    let sampler = CropSampler::new(width, height, crop);
    let (out_w, out_h) = sampler.size;
    let mut out = vec![0.0; out_w * out_h];
    out.par_chunks_mut(out_w).enumerate().for_each(|(oy, row)| {
        for (ox, value) in row.iter_mut().enumerate() {
            let (fx, fy) = sampler.source(ox, oy);
            *value = sample_bilinear_scalar(values, width, height, fx, fy);
        }
    });
    (out, out_w, out_h)
}

/// Transform a crop defined in the pre-`delta` oriented frame into the
/// post-`delta` frame, so it keeps selecting the same image content. Applies
/// the same `(transpose, flip_x, flip_y)` steps as [`apply_orientation`], in
/// the same order, to the normalized crop rectangle.
pub fn remap_crop(crop: Crop, delta: Orientation) -> Crop {
    let (transpose, flip_x, flip_y) = delta.decompose();
    let (mut x, mut y, mut width, mut height) = (crop.x, crop.y, crop.width, crop.height);
    if transpose {
        (x, y, width, height) = (y, x, height, width);
    }
    if flip_x {
        x = 1.0 - x - width;
    }
    if flip_y {
        y = 1.0 - y - height;
    }
    // An odd number of reflections flips handedness, which reverses the sense
    // of the straighten angle; rotations alone (even reflections) preserve it.
    let reflected = transpose ^ flip_x ^ flip_y;
    let angle = if reflected { -crop.angle } else { crop.angle };
    Crop {
        x,
        y,
        width,
        height,
        angle,
    }
}

/// Bilinear sample at fractional pixel `(fx, fy)` (pixel *centers* at integer
/// coords), clamping to the image edge so out-of-bounds reads repeat the border
/// rather than introducing black.
pub(crate) fn sample_bilinear(
    rgba: &[u8],
    width: usize,
    height: usize,
    fx: f32,
    fy: f32,
) -> [u8; 4] {
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = fx - x0;
    let ty = fy - y0;

    let x0 = (x0 as i64).clamp(0, width as i64 - 1) as usize;
    let y0 = (y0 as i64).clamp(0, height as i64 - 1) as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);

    let at = |x: usize, y: usize| -> &[u8] {
        let i = (y * width + x) * 4;
        &rgba[i..i + 4]
    };
    let p00 = at(x0, y0);
    let p10 = at(x1, y0);
    let p01 = at(x0, y1);
    let p11 = at(x1, y1);

    let mut out = [0u8; 4];
    for c in 0..4 {
        let top = p00[c] as f32 * (1.0 - tx) + p10[c] as f32 * tx;
        let bot = p01[c] as f32 * (1.0 - tx) + p11[c] as f32 * tx;
        out[c] = (top * (1.0 - ty) + bot * ty + 0.5) as u8;
    }
    out
}

pub(crate) fn sample_bilinear_scalar(
    values: &[f32],
    width: usize,
    height: usize,
    fx: f32,
    fy: f32,
) -> f32 {
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = fx - x0;
    let ty = fy - y0;

    let x0 = (x0 as i64).clamp(0, width as i64 - 1) as usize;
    let y0 = (y0 as i64).clamp(0, height as i64 - 1) as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let at = |x: usize, y: usize| values[y * width + x];
    let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
    let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
    top * (1.0 - ty) + bottom * ty
}

#[cfg(test)]
#[path = "geometry_tests.rs"]
mod tests;
