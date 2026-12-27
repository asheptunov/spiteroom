//! Suppress mottling between the 8-pixel transform and broad lighting changes.
//! Use a plane so that the correction has no reason to flatten a gentle slope.
use super::{smoothstep, Block};

pub(in crate::render) struct Neighborhood<'a> {
    pub y: &'a [f32],
    pub width: usize,
    pub left: isize,
    pub top: isize,
    pub enabled: bool,
}

pub(in crate::render) struct Plane {
    weight: f32,
    dc: f32,
    horizontal: f32,
    vertical: f32,
}

impl Plane {
    pub fn subtract(&self, removed: &mut Block, dc: f32, low: [(usize, usize, f32); 3]) {
        let adjust = |value: &mut f32, original: f32, target: f32| {
            *value += self.weight * (original - *value - target);
        };
        adjust(&mut removed[0][0], dc, self.dc);
        for ((j, i, input), target) in low.into_iter().zip([self.horizontal, self.vertical, 0.]) {
            adjust(&mut removed[j][i], input, target);
        }
    }
}

impl Neighborhood<'_> {
    pub fn fit(&self, mean: f32, limit: f32, sigma: f32, strength: f32) -> Option<Plane> {
        if !self.enabled || mean >= 0.06 || self.left < 8 || self.top < 8 {
            return None;
        }
        let x = self.left as usize - 8;
        let row = self.top as usize - 8;
        if x + 24 > self.width || row + 24 > self.y.len() / self.width {
            return None;
        }
        let scale = sigma.max(limit);
        // The middle 2×2 pixels of each 4×4 cell estimate its signal.
        // Also measure the residual against immediate neighbors. A clean
        // gradual transition can have high amplitude but little roughness.
        let mut grid = [[0.; 6]; 6];
        let mut peak = 0.0_f32;
        let (mut sum, mut sx, mut sy, mut rough) = (0., 0., 0., 0.);
        let y = self.y;
        let w = self.width;
        for (j, cells) in grid.iter_mut().enumerate() {
            let start = (row + 4 * j + 2) * w + x + 2;
            for (i, cell) in cells.iter_mut().enumerate() {
                let k = start + 4 * i;
                let v = (y[k - w - 1] + y[k - w] + y[k - 1] + y[k]) * 0.25;
                peak = peak.max((v - mean).abs());
                if peak >= 2.2 * scale {
                    return None;
                }
                *cell = v;
                sum += v;
                sx += (4. * i as f32 - 10.) * v;
                sy += (4. * j as f32 - 10.) * v;
                let nearby = (y[k - 1] + y[k + 1] + y[k - w] + y[k + w]) * 0.25;
                rough += (y[k] - nearby).powi(2);
            }
        }
        // Require measurable pixel-scale noise (reject clean gradual slopes)
        // and reject high-contrast aliasing gratings above the noise scale.
        let roughness = (rough / 36.).sqrt() / scale;
        let strength = strength
            * smoothstep(1.30, 1.95, sigma / limit)
            * smoothstep(0.20, 0.45, roughness)
            * (1. - smoothstep(1.30, 2.00, roughness))
            * (1. - smoothstep(1.40, 2.20, peak / scale))
            * (1. - smoothstep(0.020, 0.060, mean));
        if strength <= 0. {
            return None;
        }
        // Use both diagonals in each cell of the coarse grid. Coherent
        // structure, nearly uniform areas and strong contrast are protected.
        let (mut xx, mut yy, mut xy) = (0., 0., 0.);
        for pair in grid.windows(2) {
            for i in 0..5 {
                let dx = pair[0][i] - pair[1][i + 1];
                let dy = pair[0][i + 1] - pair[1][i];
                xx += dx * dx;
                yy += dy * dy;
                xy += dx * dy;
            }
        }
        let rms = ((xx + yy) / 50.).sqrt() / scale;
        let coherence = ((xx - yy).powi(2) + 4. * xy * xy).sqrt() / (xx + yy).max(1e-16);
        let weight = 0.80
            * strength
            * smoothstep(0.25, 0.45, rms)
            * (1. - smoothstep(0.76, 1.08, rms))
            * (1. - smoothstep(0.18, 0.40, coherence));
        // Σ x² = Σ y² = 1680 on this centered grid. Project a unit slope
        // onto the first cosine and the constant basis on the other axis.
        const SCALE: f32 = -18.22164 / 1680.;
        Some(Plane {
            weight,
            dc: sum * (8. / 36.),
            horizontal: sx * SCALE,
            vertical: sy * SCALE,
        })
    }
}
