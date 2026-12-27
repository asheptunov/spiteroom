//! Color of pixels next to and on an edge.
//!
//! Reconstructing a hard edge can leave colors that neither side has, in
//! stretches too long to average out. The pixels of an edge are a mix of its
//! two sides, so their color follows from the clean areas around them.
use super::{falloff, Blocks, Roots, Surroundings};
use crate::render::smoothstep;

/// How many blocks away a side may lie.
pub(super) const REACH: isize = 2;
const SIZE: isize = 2 * REACH + 1;
const COUNT: usize = (SIZE * SIZE) as usize;
/// A block is clean if it is this far from being on an edge itself. See
/// [`between`](super::between).
const CLEAN: f32 = 0.5;
/// Difference in brightness between the sides of an edge.
const EDGE: f32 = 0.05;
/// Below this, there are no two sides.
const FAINT: f32 = 0.02;
/// How far brightness may stray on the way from one side to the other, to which
/// noise adds. More than that is a line, which has a color of its own.
const STRAY: f32 = 0.01;
const NOISE: f32 = 3.;
/// Close to 1, the limit of the sensor, a channel is clipped and the color of a
/// side is wrong.
const CLIPPED: [f32; 2] = [0.7, 0.9];

/// Unlike `hypot`, this rounds the same way on every system, as saved photos
/// must.
pub(super) fn length([x, y]: [f32; 2]) -> f32 {
    (x * x + y * y).sqrt()
}

/// Sums over the clean blocks of one side.
#[derive(Clone, Copy, Default)]
struct Side {
    weight: f32,
    /// Linear brightness, red and blue.
    color: [f32; 3],
    /// Position relative to the pixel, in blocks.
    at: [f32; 2],
}

impl Side {
    fn mean(self) -> Self {
        Self {
            weight: self.weight,
            color: self.color.map(|c| c / self.weight),
            at: self.at.map(|c| c / self.weight),
        }
    }
}

impl Blocks<'_> {
    /// Index of a block, the closest one if it lies outside.
    #[inline]
    pub(super) fn index(&self, i: isize, j: isize) -> usize {
        let (width, height) = (self.planes.qw, self.rows);
        j.clamp(0, height as isize - 1) as usize * width + i.clamp(0, width as isize - 1) as usize
    }

    /// The mix of both sides for a pixel of brightness `own` at `(u, v)`, in
    /// blocks, and how much to use it. `unknown` is 1 if no block around the
    /// pixel is as bright as the pixel.
    pub(super) fn mix_of_sides(
        &self,
        (u, v): (f32, f32),
        own: f32,
        roots: Roots,
        unknown: f32,
        around: Surroundings,
    ) -> Option<([f32; 2], f32)> {
        let y = &self.planes.y;
        let (i, j) = (u.round() as isize, v.round() as isize);
        let blocks: [usize; COUNT] = std::array::from_fn(|n| {
            let n = n as isize;
            self.index(i - REACH + n % SIZE, j - REACH + n / SIZE)
        });
        let light = blocks.map(|k| y[k]);
        let mixed = blocks.map(|k| self.mixed[k]);
        let (mut low, mut high) = (f32::MAX, f32::MIN);
        for (&y, &mixed) in light.iter().zip(&mixed) {
            let counts = mixed < 1.5 * CLEAN;
            low = low.min(if counts { y } else { f32::MAX });
            high = high.max(if counts { y } else { f32::MIN });
        }
        if low >= high {
            return None;
        }
        let (low, high) = (roots.of(low), roots.of(high));
        // Most pixels are far from any edge. Stop early for them.
        if high - low <= if unknown > 0. { FAINT } else { EDGE } {
            return None;
        }
        let middle = 0.5 * (low + high);
        let mut sides = [Side::default(); 2];
        for (n, &k) in blocks.iter().enumerate() {
            let clean = 1. - smoothstep(CLEAN, 2. * CLEAN, mixed[n]);
            if clean <= 0. {
                continue;
            }
            let block = roots.of(light[n]);
            let n = n as isize;
            let (a, b) = (i - REACH + n % SIZE, j - REACH + n / SIZE);
            let at = [a as f32 - u, b as f32 - v];
            let weight = clean * falloff(0.5 * (at[0] * at[0] + at[1] * at[1]));
            let [red, blue] = self.color.map(|plane| (block + plane[k]).max(0.).powi(2));
            let side = &mut sides[(block > middle) as usize];
            side.weight += weight;
            for (sum, c) in side.color.iter_mut().zip([block * block, red, blue]) {
                *sum += weight * c;
            }
            for (sum, c) in side.at.iter_mut().zip(at) {
                *sum += weight * c;
            }
        }
        let near = smoothstep(0.02, 0.2, sides[0].weight.min(sides[1].weight));
        if near <= 0. {
            return None;
        }
        let [dark, bright] = sides.map(Side::mean);
        let ends = [dark, bright].map(|side| side.color[0].sqrt());
        let gap = ends[1] - ends[0];
        let [l, red, blue] = bright.color;
        let gains = self.planes.wb;
        let green = 2. * l - 0.5 * (red + blue);
        let highest = green.max(red / gains[0]).max(blue / gains[1]);
        let amount = near
            * (1. - smoothstep(CLIPPED[0], CLIPPED[1], highest))
            * smoothstep(FAINT, 3. * FAINT, gap)
            * unknown.max(smoothstep(EDGE, 2. * EDGE, gap));
        if amount <= 0. {
            return None;
        }
        let direction = [0, 1].map(|c| bright.at[c] - dark.at[c]);
        let noise = NOISE * roots.noise;
        let most = 2. * STRAY + noise;
        let stray = around.stray(direction, gains, roots, own, ends, most)?;
        let amount = amount * (1. - smoothstep(STRAY, 2. * STRAY, stray - noise));
        let part = ((own * own - dark.color[0]) / (bright.color[0] - dark.color[0])).clamp(0., 1.);
        let [l, red, blue] =
            std::array::from_fn(|c| dark.color[c] + part * (bright.color[c] - dark.color[c]));
        let color = [red, blue].map(|c| own * ((c / l.max(1e-6)).sqrt() - 1.));
        Some((color, amount))
    }
}
