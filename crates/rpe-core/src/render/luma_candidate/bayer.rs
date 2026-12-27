//! Reduce variation between overlapping Bayer block means in noisy shadows.
use super::{midband::Neighborhood, smoothstep, Block};

type Grid = [[f32; 4]; 4];

fn cells(area: &Neighborhood<'_>) -> Option<Grid> {
    let (x, y) = (
        usize::try_from(area.left - 4).ok()?,
        usize::try_from(area.top - 4).ok()?,
    );
    if x + 16 > area.width || y + 16 > area.y.len() / area.width {
        return None;
    }
    Some(std::array::from_fn(|j| {
        std::array::from_fn(|i| {
            let mut sum = 0.;
            for r in 0..4 {
                let start = (y + 4 * j + r) * area.width + x + 4 * i;
                sum += area.y[start..start + 4].iter().sum::<f32>();
            }
            sum * 0.0625
        })
    }))
}

// Normalized eigenvalue gap of the local gradient tensor on diagonal axes.
// Line texture and lighting gradients concentrate energy along one direction.
fn coherence(a: &Grid) -> f32 {
    let (mut xx, mut yy, mut xy) = (0., 0., 0.);
    for pair in a.windows(2) {
        for i in 0..3 {
            let u = pair[1][i + 1] - pair[0][i];
            let v = pair[1][i] - pair[0][i + 1];
            xx += u * u;
            yy += v * v;
            xy += u * v;
        }
    }
    ((xx - yy).powi(2) + 4. * xy * xy).sqrt() / (xx + yy).max(1e-20)
}

// Each strip compares the central 8x8 to a symmetric 8x16 average.
// The difference vanishes on ramps. Prefer the quieter of the two axes.
fn estimate(a: &Grid, sigma: f32) -> f32 {
    let row = a.map(|line| (line[1] + line[2]) * 0.5);
    let col = std::array::from_fn(|i| (a[1][i] + a[2][i]) * 0.5);
    let mut sum = 0.;
    let mut weight = 0.;
    for strip in [row, col] {
        let energy = strip.windows(2).map(|v| (v[1] - v[0]).powi(2)).sum::<f32>() / 3.;
        let w = 1. / (energy + (0.15 * sigma).powi(2));
        weight += w;
        sum += w * ((strip[1] - strip[0]) + (strip[2] - strip[3])) * 0.25;
    }
    sum / weight
}

pub(in crate::render) fn correction(area: &Neighborhood<'_>, freq: &Block, sigma: f32) -> f32 {
    let center = freq[0][0] * 0.125;
    let ac = freq[0][1].abs().max(freq[1][0].abs()).max(freq[1][1].abs());
    if center >= 0.08 || ac >= 4. * sigma || sigma < 0.0005 {
        return 0.;
    }
    let Some(grid) = cells(area) else { return 0. };
    let mean = grid.as_flattened().iter().sum::<f32>() * 0.0625;
    let limit = 0.0005 + 0.009 * mean.clamp(0., 1.).sqrt();
    let mut weight = smoothstep(1., 2.5, sigma / limit)
        * (1. - smoothstep(0.040, 0.075, mean))
        * (1. - smoothstep(0.068, 0.080, center));
    if weight <= 0. {
        return 0.;
    }
    let mut peak: f32 = 0.;
    let mut power = 0.;
    for v in grid.as_flattened() {
        let d = v - mean;
        peak = peak.max(d.abs());
        power += d * d;
    }
    // Four-by-four means of white noise have a quarter of its deviation.
    // Stop on structure, isolated edges and already smooth patches.
    let rms = 0.25 * power.sqrt() / sigma;
    weight *= smoothstep(0.08, 0.18, rms)
        * (1. - smoothstep(0.36, 0.56, rms))
        * (1. - smoothstep(0.75, 1.4, peak / sigma))
        * (1. - smoothstep(0.38, 0.68, coherence(&grid)))
        * (1. - smoothstep(2., 4., ac / sigma));
    // DC is eight times the mean. Correct at most 70% of the estimate.
    8. * 0.70 * weight * estimate(&grid, sigma)
}
