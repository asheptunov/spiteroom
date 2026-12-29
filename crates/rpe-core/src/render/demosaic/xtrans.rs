//! Even out the fine grain and mosaic pattern that X-Trans reconstruction
//! leaves in brightness (#715).
//!
//! Lightroom's one- to three-pixel detail is softer than ours before it
//! sharpens, by the same amount in flat and textured areas. Sharpening without
//! this step turns the difference into bright and dark dots.
use super::{fill_tiled, is_cancelled, neutral_gains, phases, roi, DecodedRaw, Frame, BAND};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Finished pixels needed on each side.
const REACH: usize = 3;
const SIZE: usize = 2 * REACH + 1;
/// One corner of the symmetric kernel, center first. Fitted to Lightroom
/// exports of four photos with sharpening off, and checked by leaving out each
/// photo in turn.
const CORNER: [[f32; REACH + 1]; REACH + 1] = [
    [0.549_14, 0.117_05, -0.033_52, 0.010_75],
    [0.117_05, 0.038_52, -0.010_44, 0.005_58],
    [-0.033_52, -0.010_44, -0.005_21, -0.002_20],
    [0.010_75, 0.005_58, -0.002_20, -0.000_76],
];
/// Keeps the square root below away from its steep start.
const OFFSET: f32 = 0.002;

fn kernel() -> [[f32; SIZE]; SIZE] {
    let k: [[f32; SIZE]; SIZE] = std::array::from_fn(|j| {
        std::array::from_fn(|i| CORNER[j.abs_diff(REACH)][i.abs_diff(REACH)])
    });
    // Flat areas must come through unchanged.
    let total: f32 = k.as_flattened().iter().sum();
    k.map(|row| row.map(|v| v / total))
}

/// What to subtract from linear brightness, given its square root `value` and
/// that root after filtering. Working on the root keeps bright edges from
/// casting dark halos, and staying linear in the change nearly keeps the average.
fn shift(value: f32, filtered: f32) -> f32 {
    2. * filtered * (value - filtered)
}

pub(super) fn fill(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x0, y0, w): (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let (kernel, gains) = (kernel(), neutral_gains(raw));
    // Reconstruct a little more than the output, up to the render area's edge.
    let left = x0.saturating_sub(REACH).max(rx);
    let right = (x0 + w + REACH).min(rx + rw);
    let wide = right - left;
    let phases = phases(frame, wide);
    cam.par_chunks_mut(w * BAND)
        .enumerate()
        .try_for_each(|(band, rows)| {
            let y0 = y0 + band * BAND;
            let top = y0.saturating_sub(REACH).max(ry);
            let bottom = (y0 + rows.len() / w + REACH).min(ry + rh);
            let mut color = vec![[0.; 3]; wide * (bottom - top)];
            let area = (left, top, wide);
            fill_tiled::<6>(frame, raw, area, &mut color, cancel, &phases)?;
            // Pad each line of brightness once. Now a tap reads a contiguous
            // row without a coordinate lookup for each pixel in the window.
            let pitch = w + 2 * REACH;
            let inset = left + REACH - x0;
            let mut root = vec![0.; pitch * (bottom - top)];
            for (dst, src) in root.chunks_mut(pitch).zip(color.chunks_exact(wide)) {
                for (value, c) in dst[inset..].iter_mut().zip(src) {
                    let y = 0.25 * (gains[0] * c[0] + 2. * c[1] + gains[2] * c[2]);
                    *value = (y + OFFSET).max(0.).sqrt();
                }
                let (first, last) = (dst[inset], dst[inset + wide - 1]);
                dst[..inset].fill(first);
                dst[inset + wide..].fill(last);
            }
            let mut filtered = vec![0.; w];
            for (v, row) in rows.chunks_mut(w).enumerate() {
                if is_cancelled(cancel) {
                    return None;
                }
                // Apply each tap across the row, preserving the original
                // accumulation order for every pixel.
                filtered.fill(0.);
                for (j, taps) in kernel.iter().enumerate() {
                    let y = (y0 + v + j).clamp(top + REACH, bottom - 1 + REACH) - top - REACH;
                    let line = &root[y * pitch..(y + 1) * pitch];
                    for (k, tap) in taps.iter().enumerate() {
                        for (out, value) in filtered.iter_mut().zip(&line[k..]) {
                            *out += tap * value;
                        }
                    }
                }
                let middle = (y0 + v - top) * wide + x0 - left;
                let center = (y0 + v - top) * pitch + REACH;
                for (u, pixel) in row.iter_mut().enumerate() {
                    let shift = shift(root[center + u], filtered[u].max(0.));
                    let original = color[middle + u];
                    *pixel = std::array::from_fn(|c| original[c] - shift / gains[c]);
                }
            }
            Some(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_rows_match_clamped_taps_for_tiny_and_offset_crops() {
        use crate::render::tests::{synth_raw, XTRANS};
        let (w, h) = (53, BAND + 15);
        let mut raw = synth_raw(w, h, 4095, [1.6, 1., 1.5, 1.], None, |x, y| {
            ((x * 709 + y * 29 + x * y) % 3000) as u16
        });
        raw.metadata.cfa_pattern = XTRANS.into();
        raw.metadata.black_levels = vec![64.; 36];
        let frame = Frame::new(&raw);
        let mut camera = vec![[0.; 3]; w * h];
        fill_tiled::<6>(
            &frame,
            &raw,
            (0, 0, w),
            &mut camera,
            None,
            &phases(&frame, w),
        )
        .unwrap();
        let gains = neutral_gains(&raw);
        let brightness = |x: usize, y: usize| {
            let [r, g, b] = camera[y * w + x];
            let luma = 0.25 * (gains[0] * r + 2. * g + gains[2] * b);
            (luma + OFFSET).max(0.).sqrt()
        };
        let taps = kernel();
        for (x, y, width, height) in [(0, 0, w, h), (1, 2, 1, 1), (9, 8, w - 10, h - 9)] {
            let mut image = vec![[0.; 3]; width * height];
            fill(&frame, &raw, (x, y, width), &mut image, None).unwrap();
            for (k, pixel) in image.iter().enumerate() {
                let (u, v) = (x + k % width, y + k / width);
                let mut filtered = 0.;
                for (j, row) in taps.iter().enumerate() {
                    for (i, tap) in row.iter().enumerate() {
                        let at = |p: usize, len: usize| p.saturating_sub(REACH).min(len - 1);
                        filtered += tap * brightness(at(u + i, w), at(v + j, h));
                    }
                }
                let delta = shift(brightness(u, v), filtered.max(0.));
                let expected: [f32; 3] =
                    std::array::from_fn(|c| camera[v * w + u][c] - delta / gains[c]);
                assert_eq!(
                    pixel.map(f32::to_bits),
                    expected.map(f32::to_bits),
                    "at {u},{v}"
                );
            }
        }
    }

    #[test]
    fn kernel_keeps_flat_areas_and_softens_one_pixel_patterns() {
        let k = kernel();
        let gain = |fx: f32, fy: f32| {
            let mut sum = 0.;
            for (j, row) in k.iter().enumerate() {
                for (i, v) in row.iter().enumerate() {
                    let at = |n: usize, f: f32| (n as f32 - REACH as f32) * f;
                    sum += v * (std::f32::consts::TAU * (at(i, fx) + at(j, fy))).cos();
                }
            }
            sum
        };
        assert!((gain(0., 0.) - 1.).abs() < 1e-6);
        // Detail 8 px wide stays. One-pixel lines and dots mostly go.
        assert!(gain(0.125, 0.) > 0.95);
        assert!(gain(0.5, 0.) < 0.25 && gain(0.5, 0.5) < 0.25);
        assert_eq!(gain(0.2, 0.), gain(0., 0.2));
    }

    #[test]
    fn dark_pixels_beside_a_bright_edge_stay_above_black() {
        for (dark, filtered) in [(0.02f32, 0.05f32), (0.02, 0.0), (0., 0.03)] {
            let root = (dark + OFFSET).sqrt();
            assert!(dark - shift(root, filtered) >= -OFFSET);
        }
        assert_eq!(shift(0.4, 0.4), 0.);
    }
}
