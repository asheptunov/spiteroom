//! Color of pixels that the blocks around them do not describe, such as those
//! of a line only a few pixels wide, or halfway up an edge.
use super::{falloff, Roots};

/// How far to look, in pixels.
pub(crate) const REACH: usize = 6;
/// Brightness tolerance, to which noise adds.
const BRIGHTNESS: f32 = 0.05;
const NOISE: f32 = 1.5;
/// How much less a pixel counts at the full distance.
const DISTANCE: f32 = 0.2;
/// This many pixels of similar brightness count as much as the blocks.
const ENOUGH: f32 = 8.;

/// The unfiltered pixels around one of them.
#[derive(Clone, Copy)]
pub(crate) struct Surroundings<'a> {
    pub cam: &'a [[f32; 3]],
    pub width: usize,
    pub at: (usize, usize),
}

impl Surroundings<'_> {
    /// Average color of the pixels as bright as `own`, and how far to trust it.
    /// Colors that lens fringes add on the two sides of a line cancel out.
    pub(super) fn color(self, gains: [f32; 2], roots: Roots, own: f32) -> ([f32; 2], f32) {
        let (x, y) = self.at;
        let height = self.cam.len() / self.width;
        let limit = BRIGHTNESS.powi(2) + (NOISE * roots.noise).powi(2);
        let by_y = 0.5 / limit;
        let by_distance = DISTANCE / (REACH * REACH) as f32;
        // `falloff` is zero beyond this. Skip the square roots there.
        let range = 4.01 * limit.sqrt();
        let low = (own - range).max(0.).powi(2) - roots.offset;
        let high = (own + range).powi(2) - roots.offset;
        let (mut sum, mut total) = ([0f32; 2], 0f32);
        for v in y.saturating_sub(REACH)..(y + REACH + 1).min(height) {
            let left = x.saturating_sub(REACH);
            let right = (x + REACH + 1).min(self.width);
            let row = &self.cam[v * self.width + left..v * self.width + right];
            for (u, &[r, g, b]) in (left..right).zip(row) {
                let (r, b) = (r * gains[0], b * gains[1]);
                let l = (r + 2. * g + b) * 0.25;
                if l < low || l > high {
                    continue;
                }
                let root = roots.of(l);
                let distance = (u.abs_diff(x).pow(2) + v.abs_diff(y).pow(2)) as f32;
                let weight = falloff((root - own).powi(2) * by_y + distance * by_distance);
                total += weight;
                sum[0] += weight * (roots.of(r) - root);
                sum[1] += weight * (roots.of(b) - root);
            }
        }
        if total > 0. {
            (sum.map(|s| s / total), total / (total + ENOUGH))
        } else {
            ([0.; 2], 0.)
        }
    }
}
