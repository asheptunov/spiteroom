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
}
