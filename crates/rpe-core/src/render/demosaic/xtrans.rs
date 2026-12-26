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
            let root: Vec<f32> = color
                .iter()
                .map(|c| {
                    let y = 0.25 * (gains[0] * c[0] + 2. * c[1] + gains[2] * c[2]);
                    (y + OFFSET).max(0.).sqrt()
                })
                .collect();
            // Repeat the outermost pixels past the edge of the render area.
            let columns: Vec<usize> = (0..w + 2 * REACH)
                .map(|u| (x0 + u).clamp(left + REACH, right - 1 + REACH) - left - REACH)
                .collect();
            for (v, row) in rows.chunks_mut(w).enumerate() {
                if is_cancelled(cancel) {
                    return None;
                }
                let lines: [&[f32]; SIZE] = std::array::from_fn(|j| {
                    let y = (y0 + v + j).clamp(top + REACH, bottom - 1 + REACH) - top - REACH;
                    &root[y * wide..(y + 1) * wide]
                });
                let middle = (y0 + v - top) * wide + x0 - left;
                for (u, pixel) in row.iter_mut().enumerate() {
                    let mut filtered = 0.;
                    for (line, taps) in lines.iter().zip(&kernel) {
                        for (&x, tap) in columns[u..u + SIZE].iter().zip(taps) {
                            filtered += tap * line[x];
                        }
                    }
                    let shift = shift(root[middle + u], filtered.max(0.));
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
