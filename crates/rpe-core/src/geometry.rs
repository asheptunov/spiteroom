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
    debug_assert_eq!(values.len(), width * height);
    let (transpose, flip_x, flip_y) = orientation.decompose();
    let (out_w, out_h) = if transpose {
        (height, width)
    } else {
        (width, height)
    };

    let mut out = vec![0.0; out_w * out_h];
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
    let w = width as f32;
    let h = height as f32;

    // Crop rectangle in source pixels.
    let crop_w = (crop.width * w).max(1.0);
    let crop_h = (crop.height * h).max(1.0);
    let center_x = crop.x * w + crop_w / 2.0;
    let center_y = crop.y * h + crop_h / 2.0;

    let out_w = crop_w.round().max(1.0) as usize;
    let out_h = crop_h.round().max(1.0) as usize;

    // Rotate the *output* sample offset back into source space. Positive angle
    // rotates the framing clockwise, so the source is sampled at the inverse.
    let theta = crop.angle.to_radians();
    let (sin, cos) = theta.sin_cos();

    let mut out = vec![0u8; out_w * out_h * 4];
    out.par_chunks_mut(out_w * 4)
        .enumerate()
        .for_each(|(oy, row)| {
            for ox in 0..out_w {
                // Output pixel center, relative to the crop center.
                let dx = ox as f32 + 0.5 - out_w as f32 / 2.0;
                let dy = oy as f32 + 0.5 - out_h as f32 / 2.0;
                // Sample at R(-angle)·offset so a positive angle rotates the
                // framing clockwise (Lightroom's straighten convention).
                let src_x = center_x + (cos * dx + sin * dy);
                let src_y = center_y + (-sin * dx + cos * dy);
                let px = sample_bilinear(rgba, width, height, src_x - 0.5, src_y - 0.5);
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
    let w = width as f32;
    let h = height as f32;
    let crop_w = (crop.width * w).max(1.0);
    let crop_h = (crop.height * h).max(1.0);
    let center_x = crop.x * w + crop_w / 2.0;
    let center_y = crop.y * h + crop_h / 2.0;
    let out_w = crop_w.round().max(1.0) as usize;
    let out_h = crop_h.round().max(1.0) as usize;
    let (sin, cos) = crop.angle.to_radians().sin_cos();

    let mut out = vec![0.0; out_w * out_h];
    out.par_chunks_mut(out_w).enumerate().for_each(|(oy, row)| {
        for (ox, value) in row.iter_mut().enumerate() {
            let dx = ox as f32 + 0.5 - out_w as f32 / 2.0;
            let dy = oy as f32 + 0.5 - out_h as f32 / 2.0;
            let src_x = center_x + (cos * dx + sin * dy);
            let src_y = center_y + (-sin * dx + cos * dy);
            *value = sample_bilinear_scalar(values, width, height, src_x - 0.5, src_y - 0.5);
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
fn sample_bilinear(rgba: &[u8], width: usize, height: usize, fx: f32, fy: f32) -> [u8; 4] {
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

fn sample_bilinear_scalar(values: &[f32], width: usize, height: usize, fx: f32, fy: f32) -> f32 {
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
mod tests {
    use super::*;

    /// All 8 EXIF orientations, for exhaustive search/iteration in tests.
    const ALL_ORIENTATIONS: [Orientation; 8] = [
        Orientation::Normal,
        Orientation::MirrorHorizontal,
        Orientation::Rotate180,
        Orientation::MirrorVertical,
        Orientation::MirrorHorizontalRotate270,
        Orientation::Rotate90,
        Orientation::MirrorHorizontalRotate90,
        Orientation::Rotate270,
    ];

    /// 2x3 RGBA image where each pixel's red channel encodes `y*10 + x` so we can
    /// track where pixels land after a transform. Green = x, blue = y.
    fn ramp(width: usize, height: usize) -> Vec<u8> {
        let mut v = vec![0u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let i = (y * width + x) * 4;
                v[i] = (y * 10 + x) as u8;
                v[i + 1] = x as u8;
                v[i + 2] = y as u8;
                v[i + 3] = 255;
            }
        }
        v
    }

    fn red_at(buf: &[u8], w: usize, x: usize, y: usize) -> u8 {
        buf[(y * w + x) * 4]
    }

    #[test]
    fn orientation_normal_is_unchanged() {
        let src = ramp(2, 3);
        let (out, w, h) = apply_orientation(&src, 2, 3, Orientation::Normal);
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, src);
    }

    #[test]
    fn rotate90_cw_swaps_dims_and_moves_corners() {
        // Source 2x3. Rotate 90 CW -> 3x2. Top-left source (0,0) should land at
        // the top-right of the output.
        let src = ramp(2, 3);
        let (out, w, h) = apply_orientation(&src, 2, 3, Orientation::Rotate90);
        assert_eq!((w, h), (3, 2));
        assert_eq!(red_at(&out, w, w - 1, 0), red_at(&src, 2, 0, 0)); // TL -> TR
        assert_eq!(red_at(&out, w, 0, 0), red_at(&src, 2, 0, h)); // bottom-left src -> TL
    }

    #[test]
    fn scalar_orientation_matches_rgba_pixel_mapping() {
        let scalar = vec![0.0, 0.1, 0.2, 0.3, 0.4, 0.5];
        let rgba: Vec<u8> = scalar
            .iter()
            .flat_map(|v| {
                let byte = (*v * 100.0 + 0.5) as u8;
                [byte, byte, byte, 255]
            })
            .collect();
        for orientation in ALL_ORIENTATIONS {
            let (sv, sw, sh) = apply_orientation_scalar(&scalar, 2, 3, orientation);
            let (rv, rw, rh) = apply_orientation(&rgba, 2, 3, orientation);
            assert_eq!((sw, sh), (rw, rh));
            for (value, pixel) in sv.iter().zip(rv.chunks_exact(4)) {
                assert_eq!((*value * 100.0 + 0.5) as u8, pixel[0]);
            }
        }
    }

    #[test]
    fn mirror_horizontal_flips_x() {
        let src = ramp(2, 3);
        let (out, w, h) = apply_orientation(&src, 2, 3, Orientation::MirrorHorizontal);
        assert_eq!((w, h), (2, 3));
        assert_eq!(red_at(&out, w, 0, 0), red_at(&src, 2, 1, 0));
        assert_eq!(red_at(&out, w, 1, 2), red_at(&src, 2, 0, 2));
        let _ = h;
    }

    #[test]
    fn rotate90_four_times_is_identity() {
        let src = ramp(2, 3);
        let (mut buf, mut w, mut h) = (src.clone(), 2usize, 3usize);
        for _ in 0..4 {
            let (b, nw, nh) = apply_orientation(&buf, w, h, Orientation::Rotate90);
            buf = b;
            w = nw;
            h = nh;
        }
        assert_eq!((w, h), (2, 3));
        assert_eq!(buf, src);
    }

    #[test]
    fn full_frame_crop_zero_angle_roundtrips() {
        let src = ramp(4, 4);
        let crop = Crop::default();
        let (out, w, h) = apply_crop_straighten(&src, 4, 4, &crop);
        assert_eq!((w, h), (4, 4));
        // Zero-angle, full-frame crop samples each pixel center exactly.
        assert_eq!(out, src);
    }

    #[test]
    fn crop_clips_to_rect() {
        // Crop the right half of a 4x4: x=0.5, width=0.5 -> 2 wide, 4 tall.
        let src = ramp(4, 4);
        let crop = Crop {
            x: 0.5,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        };
        let (out, w, h) = apply_crop_straighten(&src, 4, 4, &crop);
        assert_eq!((w, h), (2, 4));
        // Output (0,0) is source (2,0).
        assert_eq!(red_at(&out, w, 0, 0), red_at(&src, 4, 2, 0));
        assert_eq!(red_at(&out, w, 1, 3), red_at(&src, 4, 3, 3));
    }

    #[test]
    fn scalar_crop_preserves_fractional_coverage() {
        let src = vec![0.0, 0.25, 0.5, 0.75];
        let crop = Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        };
        let (out, w, h) = apply_crop_straighten_scalar(&src, 4, 1, &crop);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, vec![0.25, 0.5]);
    }

    #[test]
    fn straighten_positive_angle_rotates_clockwise() {
        // A positive straighten angle rotates the framing clockwise, so a marker
        // on the right edge should swing toward the bottom. Use a 90° full-frame
        // straighten on a 5x5 and check the brightest output pixel lands in the
        // bottom half (the exact landing smears half a pixel, so locate the peak
        // rather than assert an exact cell).
        let mut src = vec![0u8; 5 * 5 * 4];
        // Mark source (4,2) (right-middle) red.
        let i = (2 * 5 + 4) * 4;
        src[i] = 200;
        src[i + 3] = 255;
        let crop = Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            angle: 90.0,
        };
        let (out, w, h) = apply_crop_straighten(&src, 5, 5, &crop);
        assert_eq!((w, h), (5, 5));
        let (mut peak_y, mut peak_red) = (0usize, 0u8);
        for y in 0..h {
            for x in 0..w {
                let r = red_at(&out, w, x, y);
                if r > peak_red {
                    peak_red = r;
                    peak_y = y;
                }
            }
        }
        assert!(peak_red > 100, "marker should survive the rotation");
        assert!(
            peak_y >= 3,
            "right-edge marker should swing to the bottom (y={peak_y})"
        );
    }

    #[test]
    fn then_matches_sequential_apply_for_all_64_pairs() {
        // Ground truth: for every (a, b), apply_orientation(apply_orientation(x,
        // a), b) must equal apply_orientation(x, a.then(b)) on an asymmetric
        // ramp. This is what makes the `then` implementation choice safe.
        let src = ramp(2, 3);
        for &a in &ALL_ORIENTATIONS {
            for &b in &ALL_ORIENTATIONS {
                let (once, w1, h1) = apply_orientation(&src, 2, 3, a);
                let (sequential, w2, h2) = apply_orientation(&once, w1, h1, b);
                let (direct, w3, h3) = apply_orientation(&src, 2, 3, a.then(b));
                assert_eq!((w2, h2), (w3, h3), "dims mismatch for {a:?}.then({b:?})");
                assert_eq!(sequential, direct, "pixels mismatch for {a:?}.then({b:?})");
            }
        }
    }

    #[test]
    fn then_group_sanity() {
        use Orientation::*;
        // Normal is a two-sided identity.
        for &o in &ALL_ORIENTATIONS {
            assert_eq!(Normal.then(o), o);
            assert_eq!(o.then(Normal), o);
        }
        // Each mirror applied twice cancels out.
        assert_eq!(MirrorHorizontal.then(MirrorHorizontal), Normal);
        assert_eq!(MirrorVertical.then(MirrorVertical), Normal);
        // Four quarter-turns is a full turn.
        assert_eq!(
            Rotate90.then(Rotate90).then(Rotate90).then(Rotate90),
            Normal
        );
        assert_eq!(Rotate90.then(Rotate90), Rotate180);
    }

    #[test]
    fn remap_crop_pixel_property_all_deltas_angle_zero() {
        // apply_crop_straighten(apply_orientation(img, d), remap_crop(c, d))
        // must equal apply_orientation(apply_crop_straighten(img, c), d)
        // exactly, for an integer-aligned rect on an 8x4 ramp.
        let src = ramp(8, 4);
        let crop = Crop {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
            angle: 0.0,
        };
        for &delta in &ALL_ORIENTATIONS {
            let (oriented, ow, oh) = apply_orientation(&src, 8, 4, delta);
            let remapped = remap_crop(crop, delta);
            let (left, lw, lh) = apply_crop_straighten(&oriented, ow, oh, &remapped);

            let (cropped, cw, ch) = apply_crop_straighten(&src, 8, 4, &crop);
            let (right, rw, rh) = apply_orientation(&cropped, cw, ch, delta);

            assert_eq!((lw, lh), (rw, rh), "dims mismatch for delta {delta:?}");
            assert_eq!(left, right, "pixels mismatch for delta {delta:?}");
        }
    }

    #[test]
    fn remap_crop_angle_sign() {
        use Orientation::*;
        let crop = Crop {
            x: 0.1,
            y: 0.2,
            width: 0.3,
            height: 0.4,
            angle: 7.0,
        };
        let rotations = [Normal, Rotate90, Rotate180, Rotate270];
        let reflections = [
            MirrorHorizontal,
            MirrorVertical,
            MirrorHorizontalRotate90,
            MirrorHorizontalRotate270,
        ];
        for &d in &rotations {
            assert_eq!(remap_crop(crop, d).angle, 7.0, "rotation {d:?}");
        }
        for &d in &reflections {
            assert_eq!(remap_crop(crop, d).angle, -7.0, "reflection {d:?}");
        }
    }

    #[test]
    fn remap_crop_full_frame_stays_full_frame() {
        for &delta in &ALL_ORIENTATIONS {
            let remapped = remap_crop(Crop::default(), delta);
            assert!(
                remapped.is_full_frame(),
                "delta {delta:?} broke full-frame default: {remapped:?}"
            );
        }
    }
}
