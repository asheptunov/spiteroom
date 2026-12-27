//! Color noise reduction for current V2 edits (#715).
//!
//! Averages the color of 4x4 blocks, or of the pixels of a preview, over wider
//! and wider neighborhoods, but only across those of similar brightness and
//! color. Everything happens on square roots of the channels, where sensor noise
//! is equally strong at every brightness. Color differences measured there also keep neutral areas
//! neutral when a pixel is a little brighter or darker than its block.
//!
//! The tolerances were fitted to Lightroom exports of 22 photos at ISO 100 to
//! 20000, with its Color slider at 25 and 60.
use super::{is_cancelled, moire, stronger::Targets, AtomicBool, DenoisePlanes, NoiseModel, SCALE};
use crate::render::smoothstep;
use rayon::prelude::*;

/// How much brightness may differ, relative to the square root of the noise.
const BRIGHTNESS: f32 = 0.25;
/// How much color may differ at the first level, on the same scale.
const COLOR: f32 = 1.25;
/// Wider levels accept smaller color differences.
const COLOR_FALLOFF: f32 = 0.65;
/// Color noise left at each level, relative to that of a block. The first is for
/// cells of 2x2 pixels in large previews, the second for blocks.
const NOISE: [f32; 6] = [2.58, 1.29, 0.29, 0.125, 0.0595, 0.0297];
/// Brightness tolerance when a pixel picks among the blocks around it.
const PICK: f32 = 0.07;
/// Below this share of blocks that match a pixel, look at the pixels around it.
const KNOWN: f32 = 0.5;
/// Blocks at least this far from two opposite neighbors in brightness lie on an
/// edge or a thin line. Their color is a mix of both sides, or a lens fringe.
const EDGE: f32 = 0.06;
/// How much the difference counts on a thin line, compared to an edge.
const LINE: f32 = 0.8;
const TAPS: [f32; 5] = [1. / 16., 4. / 16., 6. / 16., 4. / 16., 1. / 16.];

mod pass;
mod sides;
mod surroundings;
use pass::{Pass, Row};
use sides::length;
pub(crate) use surroundings::{Surroundings, REACH};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reach {
    /// Each level doubles the distance. A fraction applies the last one partly.
    levels: f32,
    tolerance: f32,
}

impl Reach {
    /// `detail` and `smoothness` run from -1 to 1, with 0 as the default.
    /// Amounts below 25 use the filter of 25 and blend it in.
    pub(super) fn new(amount: f32, detail: f32, smoothness: f32) -> Self {
        Self {
            levels: 4. + smoothness,
            tolerance: (amount / 25.).max(1.).powf(0.25) * (-detail).exp2(),
        }
    }

    /// Levels to run on cells whose size makes `first` their finest level.
    fn steps(self, first: i32) -> impl Iterator<Item = (i32, usize)> {
        let count = (self.levels.ceil() as i32).min(NOISE.len() as i32 - 1);
        (first..count).map(move |level| (level, 1 << (level - first)))
    }

    /// How many cells away the result can depend on.
    fn support(self, first: i32) -> usize {
        self.steps(first).map(|(_, step)| 2 * step).sum::<usize>() + 1
    }
}

/// Finest level of a preview.
fn preview_level(downsample: usize) -> i32 {
    ((downsample as f32 / SCALE as f32).log2().round() as i32).max(-1)
}

/// Extra border a preview needs, in its own pixels.
pub(crate) fn preview_support(reach: Reach, downsample: usize) -> usize {
    reach.support(preview_level(downsample))
}

/// The square-root scale of one photo.
#[derive(Clone, Copy)]
struct Roots {
    /// Keeps the noise near black as strong as elsewhere.
    offset: f32,
    /// Brightness noise of a pixel.
    noise: f32,
}

impl Roots {
    fn new(model: NoiseModel) -> Self {
        let slope = model.a.max(1e-9);
        let offset = (model.b / slope).clamp(1e-5, 0.02);
        Self {
            offset,
            noise: 0.5 * slope.sqrt(),
        }
    }

    #[inline]
    fn of(self, linear: f32) -> f32 {
        (linear + self.offset).max(0.).sqrt()
    }
}

/// Close to `exp(-x)`, but zero from 8.
#[inline]
fn falloff(x: f32) -> f32 {
    let a = (1. - x / 8.).max(0.);
    let b = a * a;
    let c = b * b;
    c * c
}

/// How far block `k` lies from two opposite neighbors in brightness: between
/// them on an edge, above or below both on a thin line.
fn between(y: &[f32], w: usize, h: usize, k: usize) -> f32 {
    let (i, j) = (k % w, k / w);
    if i == 0 || j == 0 || i + 1 >= w || j + 1 >= h {
        return 0.;
    }
    [1, w, w + 1, w - 1].into_iter().fold(0., |most, o| {
        let (a, b) = (y[k - o] - y[k], y[k] - y[k + o]);
        let part = if a * b > 0. { 1. } else { LINE };
        f32::max(most, part * a.abs().min(b.abs()))
    })
}

/// 1 on an edge, 0 inside an area.
#[inline]
fn on_edge(between: f32) -> f32 {
    smoothstep(1., 2., between)
}

/// A block on an edge says little about the color of either side.
#[inline]
fn trust(between: f32) -> f32 {
    1. - 0.98 * on_edge(between)
}

/// Squared brightness tolerance. A block or pixel on an edge has few others of
/// its own brightness around it, so accept those of the side it is closer to.
#[inline]
fn brightness_limit(tolerance: f32, between: f32) -> f32 {
    tolerance * tolerance + on_edge(between) * (0.8 * EDGE * between).powi(2)
}

/// Colors to filter, in cells of several pixels.
struct Grid<C, P> {
    width: usize,
    height: usize,
    roots: Roots,
    gains: [f32; 2],
    /// Red or blue samples in a cell.
    samples: f32,
    /// Finest level for cells of this size.
    first: i32,
    /// Linear `Y/Cr/Cb` of a cell.
    cell: C,
    /// Linear variance that fine patterns can cause in the color of a cell.
    pattern: P,
}

/// All in square roots. `mixed` is the result of [`between`].
struct Smooth {
    y: Vec<f32>,
    mixed: Vec<f32>,
    color: Vec<[f32; 2]>,
}

impl<C, P> Grid<C, P>
where
    C: Fn(usize) -> [f32; 3] + Sync,
    P: Fn(usize) -> f32 + Sync,
{
    /// Filter the first `rows` rows. Reads as many rows below them as the
    /// result depends on, so a crop matches the whole photo exactly.
    fn smooth(&self, reach: Reach, rows: usize, cancel: Option<&AtomicBool>) -> Option<Smooth> {
        let below = reach.support(self.first);
        let (w, h) = (self.width, rows.saturating_add(below).min(self.height));
        let roots = self.roots;
        let mut y = vec![0f32; w * h];
        let mut color = vec![[0f32; 2]; w * h];
        y.par_iter_mut()
            .zip(&mut color)
            .enumerate()
            .for_each(|(k, (y, color))| {
                let [l, cr, cb] = (self.cell)(k);
                *y = roots.of(l);
                *color = [cr, cb].map(|c| roots.of(l + c) - *y);
            });
        if is_cancelled(cancel) {
            return None;
        }
        let mut mixed: Vec<f32> = (0..w * h)
            .into_par_iter()
            .map(|k| between(&y, w, h, k) / EDGE)
            .collect();
        let root = reach.tolerance * roots.noise.sqrt();
        let (trust, by_brightness): (Vec<f32>, Vec<f32>) = mixed
            .par_iter()
            .map(|&m| (trust(m), 0.5 / brightness_limit(root * BRIGHTNESS, m)))
            .unzip();
        let mut next = vec![[0f32; 2]; w * h];
        // Red and blue get a quarter of the samples each, and are amplified by
        // the white balance.
        let block_noise = 0.265 * roots.noise * (self.gains[0] + self.gains[1]).sqrt();
        for (level, step) in reach.steps(self.first) {
            let noise = 3. * reach.tolerance * block_noise * NOISE[(level + 1) as usize];
            let limit = (root * COLOR * COLOR_FALLOFF.powi(level)).powi(2) + noise.powi(2);
            let amount = (reach.levels - level as f32).clamp(0., 1.);
            let pass = Pass {
                y: &y,
                color: &color,
                trust: &trust,
                by_brightness: &by_brightness,
                size: (w, h),
                step,
            };
            next.par_chunks_mut(w).enumerate().try_for_each_init(
                || Row::new(w),
                |row, (j, out)| {
                    if is_cancelled(cancel) {
                        return None;
                    }
                    for (i, by_color) in row.by_color.iter_mut().enumerate() {
                        let k = j * w + i;
                        // Fine patterns turn into false color. Accept as much of
                        // a difference as the pattern can cause.
                        let pattern = 6. * (self.pattern)(k) / (y[k] * y[k]).max(roots.offset);
                        *by_color = 0.5 * trust[k] / (limit + pattern);
                    }
                    pass.run(j, amount, row, out);
                    Some(())
                },
            )?;
            std::mem::swap(&mut color, &mut next);
        }
        let kept = (rows * w).min(w * h);
        y.truncate(kept);
        mixed.truncate(kept);
        color.truncate(kept);
        self.restore(&y, &mut color);
        Some(Smooth { y, mixed, color })
    }

    /// An average of square roots is too low by a share of the noise variance.
    /// Add it back, or deep shadows turn green: red and blue have the most noise.
    fn restore(&self, y: &[f32], color: &mut [[f32; 2]]) {
        let roots = self.roots;
        let [red, blue] = self
            .gains
            .map(|gain| gain * roots.noise.powi(2) / self.samples);
        let green = roots.noise.powi(2) / (2. * self.samples);
        let all = (red + 4. * green + blue) / 16.;
        let lost = |noise: f32, root: f32| noise / (2. * root.max(roots.offset.sqrt()));
        color.par_iter_mut().zip(y).for_each(|(color, &y)| {
            for (c, noise) in color.iter_mut().zip([red, blue]) {
                *c += lost(noise, y + *c) - lost(all, y);
            }
        });
    }
}

/// Filter the first `rows` rows of blocks, which hold the pixels to denoise,
/// and those below them that [`Blocks::mix_of_sides`] reads.
pub(super) fn filter(
    p: &DenoisePlanes,
    reach: Reach,
    rows: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Targets> {
    let smooth = Grid {
        width: p.qw,
        height: p.qh,
        roots: Roots::new(p.noise_model()),
        gains: p.wb,
        samples: 4.,
        first: 0,
        cell: |k| [p.y[k], p.raw_cr[k], p.raw_cb[k]],
        pattern: |k| moire::extra_variance(p, k),
    }
    .smooth(
        reach,
        rows.saturating_add(sides::REACH as usize - 1),
        cancel,
    )?;
    let chroma = [0, 1].map(|c| smooth.color.iter().map(|v| v[c]).collect());
    Some(Targets::levels(chroma, smooth.mixed))
}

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
    let height = pixels.len() / width;
    let smooth = Grid {
        width,
        height,
        roots: Roots::new(noise),
        gains,
        samples: (downsample * downsample) as f32 / 4.,
        first: preview_level(downsample),
        cell,
        pattern: |_| 0.,
    }
    .smooth(reach, height, cancel)?;
    let colors = smooth.y.par_iter().zip(&smooth.color);
    pixels
        .par_iter_mut()
        .zip(colors)
        .for_each(|(pixel, (root, color))| {
            for (out, c) in pixel[1..].iter_mut().zip(color) {
                *out = (root + c).max(0.).powi(2) - root * root;
            }
        });
    Some(())
}

/// The filtered blocks around a pixel.
pub(super) struct Blocks<'a> {
    pub planes: &'a DenoisePlanes,
    pub color: [&'a [f32]; 2],
    /// [`between`] of each block.
    pub mixed: &'a [f32],
    pub rows: usize,
    /// Position of a block's center from its first pixel.
    pub center: f32,
}

impl Blocks<'_> {
    /// Linear `Cr/Cb` for a pixel of brightness `l`. `guide` is its brightness
    /// with less noise, which picks the blocks on its side of an edge. Without
    /// a match among them, `around` provides the color.
    pub(super) fn pixel(
        &self,
        (x, y): (usize, usize),
        l: f32,
        guide: f32,
        around: Option<Surroundings>,
    ) -> [f32; 2] {
        let p = self.planes;
        let roots = Roots::new(p.noise_model());
        let own = roots.of(guide);
        let u = ((x - p.x0) as f32 - self.center) / SCALE as f32;
        let v = ((y - p.y0) as f32 - self.center) / SCALE as f32;
        let (i, j) = (u.round() as isize, v.round() as isize);
        let near = |distance: f32| (1.5 - distance.abs()).max(0.).powi(2);
        let by_y = 0.5 / brightness_limit(PICK, self.mixed[self.index(i, j)]);
        let (mut sum, mut total, mut all) = ([0f32; 3], 0f32, 0f32);
        for b in j - 1..=j + 1 {
            for a in i - 1..=i + 1 {
                let k = self.index(a, b);
                let block = roots.of(p.y[k]);
                let place = near(a as f32 - u) * near(b as f32 - v);
                let weight =
                    place * trust(self.mixed[k]) * (falloff((block - own).powi(2) * by_y) + 1e-3);
                all += place;
                total += weight;
                sum[0] += weight * self.color[0][k];
                sum[1] += weight * self.color[1][k];
                sum[2] += weight * block;
            }
        }
        let [cr, cb, block] = sum.map(|s| s / total);
        // Shadows next to a bright area must not take on its full color.
        let shade = ((own + 1.5 * roots.noise) / block.max(1e-4)).min(1.);
        let mut color = [cr, cb].map(|c| shade * c);
        let unknown = smoothstep(0., 1., 1. - total / (all * KNOWN));
        if let Some(around) = around.filter(|_| unknown > 0.) {
            let (found, trust) = around.color(p.wb, roots, own);
            for (c, found) in color.iter_mut().zip(found) {
                *c += unknown * trust * (found - *c);
            }
        }
        let sides = around.and_then(|a| self.mix_of_sides((u, v), own, roots, unknown, a));
        if let Some((mix, amount)) = sides {
            // Only remove or shift color. A darker mix of a pale highlight would
            // otherwise put a strong outline around it.
            let [before, after] = [color, mix].map(length);
            let limit = (before / after.max(1e-6)).min(1.);
            for (c, mix) in color.iter_mut().zip(mix) {
                *c += amount * (limit * mix - *c);
            }
        }
        let root = roots.of(l);
        color.map(|c| (root + c).max(0.).powi(2) - root * root)
    }
}

#[cfg(test)]
#[path = "color_levels_tests.rs"]
mod tests;
