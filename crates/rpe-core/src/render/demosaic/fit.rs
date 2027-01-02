//! Demosaic square regions for a Bayer Fit image. The green-direction filter
//! alone needs 18 extra sensor rows above and below the normal margin. Long
//! strips would keep too much scratch alive if we simply made them taller.
use super::{bayer, is_cancelled, DecodedRaw, Frame};
use crate::denoise::NoiseModel;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Maximum side in sensor pixels. Keep complete output blocks together.
pub(super) const SIDE: usize = 512;

pub(super) fn reduce(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x, y, width): (usize, usize, usize),
    ds: usize,
    noise: NoiseModel,
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let side = SIDE / ds;
    cam.par_chunks_mut(width * side)
        .enumerate()
        .try_for_each(|(ty, band)| {
            // Each task borrows its own output rectangle. No second image
            // or lock is needed, even for the short last row and column.
            let mut tiles: Vec<Vec<_>> = (0..width.div_ceil(side))
                .map(|_| Vec::with_capacity(band.len() / width))
                .collect();
            for row in band.chunks_exact_mut(width) {
                for (tile, line) in tiles.iter_mut().zip(row.chunks_mut(side)) {
                    tile.push(line);
                }
            }
            tiles
                .into_par_iter()
                .enumerate()
                .try_for_each(|(tx, tile)| {
                    if is_cancelled(cancel) {
                        return None;
                    }
                    let pitch = tile[0].len() * ds;
                    let area = (x + tx * side * ds, y + ty * side * ds, pitch);
                    let mut pixels = vec![[0.; 3]; pitch * tile.len() * ds];
                    bayer::fill_rows(frame, raw, area, noise, &mut pixels, cancel, SIDE)?;
                    // Sum each complete ds × ds block in the same order as
                    // the strip path, including the final division.
                    for (row, output) in pixels.chunks_exact(pitch * ds).zip(tile) {
                        for line in row.chunks_exact(pitch) {
                            for (dst, block) in output.iter_mut().zip(line.chunks_exact(ds)) {
                                for pixel in block {
                                    for (value, c) in dst.iter_mut().zip(pixel) {
                                        *value += c;
                                    }
                                }
                            }
                        }
                        for pixel in output {
                            *pixel = pixel.map(|v| v / (ds * ds) as f32);
                        }
                    }
                    Some(())
                })
        })
}

/// X-Trans, legacy Bayer and partial-edge blocks keep their original
/// scan-line summation, but split wide strips into bounded sensor tiles.
/// Demosaic reads its halo from the full sensor, independent of tile bounds.
#[allow(clippy::too_many_arguments)]
pub(super) fn reduce_strips(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x, y, width): (usize, usize, usize),
    ds: usize,
    minor: crate::V2Minor,
    noise: NoiseModel,
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let (rx, ry, rw, rh) = super::roi(raw);
    let group = (super::BAND / ds).max(1);
    let columns = (SIDE / ds).max(1);
    cam.par_chunks_mut(width * group)
        .enumerate()
        .try_for_each(|(index, out)| {
            let top = y + index * group * ds;
            let height = (out.len() / width).saturating_mul(ds).min(ry + rh - top);
            for tx in (0..width).step_by(columns) {
                let left = x + tx * ds;
                let tile_width = columns.min(width - tx);
                let pitch = tile_width.saturating_mul(ds).min(rx + rw - left);
                // A tiny requested image can put more than SIDE sensor
                // pixels in one output block. Stream those pixels a row at
                // a time, so even that block cannot grow the scratch tile.
                if ds > SIDE {
                    let mut pixels = vec![[0.; 3]; pitch.min(SIDE)];
                    for row in 0..height {
                        for start in (0..pitch).step_by(SIDE) {
                            let line = &mut pixels[..(pitch - start).min(SIDE)];
                            super::fill(
                                frame,
                                raw,
                                (left + start, top + row, line.len()),
                                minor,
                                noise,
                                line,
                                cancel,
                            )?;
                            for pixel in line {
                                for (value, c) in out[tx].iter_mut().zip(pixel) {
                                    *value += *c;
                                }
                            }
                        }
                    }
                } else {
                    let mut pixels = vec![[0.; 3]; pitch * height.min(super::BAND)];
                    for first in (0..height).step_by(super::BAND) {
                        if is_cancelled(cancel) {
                            return None;
                        }
                        let rows = &mut pixels[..pitch * (height - first).min(super::BAND)];
                        super::fill(
                            frame,
                            raw,
                            (left, top + first, pitch),
                            minor,
                            noise,
                            rows,
                            cancel,
                        )?;
                        for (j, row) in rows.chunks_exact(pitch).enumerate() {
                            let base = (first + j) / ds * width + tx;
                            for (dst, block) in
                                out[base..base + tile_width].iter_mut().zip(row.chunks(ds))
                            {
                                for p in block {
                                    for (value, c) in dst.iter_mut().zip(p) {
                                        *value += c;
                                    }
                                }
                            }
                        }
                    }
                }
                let count = (ds.min(pitch) * ds.min(height)) as f32;
                for row in out.chunks_exact_mut(width) {
                    for pixel in &mut row[tx..tx + tile_width] {
                        for value in pixel {
                            *value /= count;
                        }
                    }
                }
            }
            Some(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{noise_model, tests::synth_raw};

    #[test]
    fn complete_blocks_across_tile_seams_match_native_strips() {
        // An odd crop and an odd tile stride exercise all four Bayer phases.
        let ds = 7;
        let width = SIDE / ds + 5;
        let height = SIDE / ds + 3;
        let (w, h) = (width * ds, height * ds);
        let raw = synth_raw(w + 1, h + 3, 4095, [1.9, 1., 1.2, 1.], None, |x, y| {
            ((x * 489 + y * 911 + x * y * 29) % 4095) as u16
        });
        let frame = Frame::new(&raw);
        let noise = noise_model(&raw, &frame);
        let mut native = vec![[0.; 3]; w * h];
        bayer::fill(&frame, &raw, (1, 3, w), noise, &mut native, None).unwrap();
        let mut fit = vec![[0.; 3]; width * height];
        let cancelled = AtomicBool::new(true);
        assert!(reduce(
            &frame,
            &raw,
            (1, 3, width),
            ds,
            noise,
            &mut fit,
            Some(&cancelled)
        )
        .is_none());
        reduce(&frame, &raw, (1, 3, width), ds, noise, &mut fit, None).unwrap();
        for (j, rgb) in fit.iter().enumerate() {
            let (x, y) = (j % width * ds, j / width * ds);
            let mut sum = [0.; 3];
            for v in y..y + ds {
                for u in x..x + ds {
                    for (s, c) in sum.iter_mut().zip(native[v * w + u]) {
                        *s += c;
                    }
                }
            }
            assert_eq!(
                rgb.map(f32::to_bits),
                sum.map(|v| (v / (ds * ds) as f32).to_bits()),
                "at {x},{y}"
            );
        }
    }

    #[test]
    fn wide_strip_and_huge_output_blocks_keep_the_native_average() {
        use crate::{render::tests::XTRANS, V2Minor};
        for (pattern, minor, scale, w, h) in [
            ("RGGB", V2Minor::V2_0, 7, 546, 105),
            (XTRANS, V2Minor::LATEST, 7, 546, 105),
            (XTRANS, V2Minor::LATEST, SIDE + 7, SIDE + 7, 9),
        ] {
            let mut raw = synth_raw(w + 1, h + 3, 4095, [1.9, 1., 1.2, 1.], None, |x, y| {
                ((x * 489 + y * 911 + x * y * 29) % 4095) as u16
            });
            raw.metadata.cfa_pattern = pattern.into();
            raw.metadata.black_levels = vec![64.; pattern.len()];
            let frame = Frame::new(&raw);
            let noise = noise_model(&raw, &frame);
            let mut native = vec![[0.; 3]; w * h];
            super::super::fill(&frame, &raw, (1, 3, w), minor, noise, &mut native, None).unwrap();
            let (width, height) = ((w / scale).max(1), (h / scale).max(1));
            let mut fit = vec![[0.; 3]; width * height];
            reduce_strips(
                &frame,
                &raw,
                (1, 3, width),
                scale,
                minor,
                noise,
                &mut fit,
                None,
            )
            .unwrap();
            for (j, rgb) in fit.iter().enumerate() {
                let (x, y) = (j % width * scale, j / width * scale);
                let (cols, rows) = (scale.min(w - x), scale.min(h - y));
                let mut sum = [0.; 3];
                for line in native.chunks_exact(w).skip(y).take(rows) {
                    for pixel in &line[x..x + cols] {
                        for (value, c) in sum.iter_mut().zip(pixel) {
                            *value += c;
                        }
                    }
                }
                assert_eq!(
                    *rgb,
                    sum.map(|v| v / (cols * rows) as f32),
                    "{pattern} {scale}: {j}"
                );
            }
        }
    }
}
