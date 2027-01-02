//! Banded Color Levels for reduced fit images.
use super::{preview_level, AtomicBool, Grid, NoiseModel, Reach, Roots};
use rayon::prelude::*;

/// Replace the linear `Cr/Cb` of a preview's pixels. `cell` has their original
/// `Y/Cr/Cb`.
pub(crate) fn filter_preview(
    pixels: &mut [[f32; 3]],
    (width, downsample): (usize, usize),
    (gains, noise): ([f32; 2], NoiseModel),
    reach: Reach,
    cell: impl Fn(usize) -> [f32; 3] + Sync,
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    // Keep the small interaction head on one grid so scrubbing does not
    // repeat any overlapping rows.
    const SMALL_PREVIEW_PIXELS: usize = 1024 * 768;
    let band_rows = if pixels.len() <= SMALL_PREVIEW_PIXELS {
        (pixels.len() / width).max(1)
    } else {
        256
    };
    filter_preview_bands(
        pixels,
        (width, downsample),
        (gains, noise),
        reach,
        cell,
        cancel,
        band_rows,
    )
}

pub(super) fn filter_preview_bands(
    pixels: &mut [[f32; 3]],
    (width, downsample): (usize, usize),
    (gains, noise): ([f32; 2], NoiseModel),
    reach: Reach,
    cell: impl Fn(usize) -> [f32; 3] + Sync,
    cancel: Option<&AtomicBool>,
    band_rows: usize,
) -> Option<()> {
    let height = pixels.len() / width;
    let first = preview_level(downsample);
    let support = reach.support(first);
    // The result only depends on a finite neighborhood. Keep one band of
    // root, color, trust and area planes live at a time. The unchanged
    // original cell closure supplies the overlapping rows on both sides.
    for top in (0..height).step_by(band_rows) {
        let bottom = (top + band_rows).min(height);
        let start = top.saturating_sub(support);
        let smooth = Grid {
            width,
            height: height - start,
            roots: Roots::new(noise),
            gains,
            samples: (downsample * downsample) as f32 / 4.,
            first,
            cell: |k| cell(start * width + k),
            pattern: |_| 0.,
        }
        .smooth(reach, bottom - start, cancel)?;
        let skip = (top - start) * width;
        let colors = smooth.y[skip..].par_iter().zip(&smooth.color[skip..]);
        pixels[top * width..bottom * width]
            .par_iter_mut()
            .zip(colors)
            .for_each(|(pixel, (root, color))| {
                for (out, c) in pixel[1..].iter_mut().zip(color) {
                    *out = (root + c).max(0.).powi(2) - root * root;
                }
            });
    }
    Some(())
}
