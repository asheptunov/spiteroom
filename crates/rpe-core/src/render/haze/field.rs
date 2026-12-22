//! Bounded linear-light atmospheric scattering estimate. Coordinates are
//! normalized over the complete, unrotated source ROI (not the display crop).
use super::{denoise, is_cancelled, smoothstep, AtomicBool};

pub(super) const LIMIT: usize = 256;

fn luminance([r, g, b]: [f32; 3], weights: [f32; 3]) -> f32 {
    weights[0] * r + weights[1] * g + weights[2] * b
}

/// Estimate atmospheric light from a band of bright, low-chroma samples.
/// Winsorize isolated speculars. Limit the inferred tint: a colorful object
/// in this band should not cast its complement over the entire frame.
fn atmosphere(samples: &[[f32; 3]], guide: &[f32], weights: [f32; 3]) -> ([f32; 3], f32) {
    let mut sorted = guide.to_vec();
    sorted.sort_unstable_by(f32::total_cmp);
    let q = |pct: usize| sorted[(sorted.len() - 1) * pct / 100];
    let high = q(98);
    let confidence = smoothstep(0.025, 0.18, high - q(2)) * smoothstep(0.12, 0.42, high);
    let mut total = 0.;
    let mut weighted = [0.; 3];
    for (&rgb, &y) in samples.iter().zip(guide) {
        let [r, g, b] = rgb;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        let weight = smoothstep(q(90).min(high - 0.03), high, y)
            * (1. - 0.92 * smoothstep(0.04, 0.25, chroma));
        total += weight;
        for (sum, v) in weighted.iter_mut().zip(rgb) {
            *sum += weight * v.min(high + 0.04);
        }
    }
    let mean = weighted.map(|v| v / total.max(1e-6));
    let gray = luminance(mean, weights);
    let air =
        mean.map(|v| (gray.clamp(0.65, 1.) + 0.20 * (v - gray).clamp(-0.25, 0.25)).clamp(0.60, 1.));
    (air, confidence)
}

/// Prepared transmission prior shared between global and local Dehaze.
/// Reuse only with the same source, WB, exposure and camera transform.
#[derive(Debug)]
pub struct Field {
    width: usize,
    height: usize,
    air: [f32; 3],
    inverse_air: [f32; 3],
    inverse_luma: f32,
    weights: [f32; 3],
    veil: Vec<f32>,
}

fn dark([r, g, b]: [f32; 3], inv: [f32; 3]) -> f32 {
    (r * inv[0]).min(g * inv[1]).min(b * inv[2]).clamp(0., 1.)
}

#[inline]
fn ordered(a: f32, b: f32) -> [f32; 2] {
    if a.total_cmp(&b).is_gt() {
        [b, a]
    } else {
        [a, b]
    }
}

#[inline]
fn sorted3([a, b, c]: [f32; 3]) -> [f32; 3] {
    let [a, b] = ordered(a, b);
    let [b, c] = ordered(b, c);
    let [a, b] = ordered(a, b);
    [a, b, c]
}

#[inline]
fn median9(rows: [[f32; 3]; 3]) -> f32 {
    // Sorting rows then columns leaves an ordered grid. The median of
    // its anti-diagonal is the fifth sample regardless of input order.
    let [a, b, c] = rows.map(sorted3);
    let high_low = sorted3([a[0], b[0], c[0]])[2];
    let middle = sorted3([a[1], b[1], c[1]])[1];
    let low_high = sorted3([a[2], b[2], c[2]])[0];
    sorted3([high_low, middle, low_high])[1]
}

// Screen isolated thin foreground lines before estimating spread. Otherwise
// one dark twig raises variance across an entire window, leaving a bright rim
// in moderately hazy skies. Neither the guidance luminance nor output pixels
// are median-filtered.
fn median3(
    src: &[f32],
    width: usize,
    height: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    let mut out = Vec::with_capacity(src.len());
    let axis = |i: usize, n: usize| [i.saturating_sub(1), i, (i + 1).min(n - 1)];
    for y in 0..height {
        if is_cancelled(cancel) {
            return None;
        }
        let rows = axis(y, height);
        for x in 0..width {
            let cols = axis(x, width);
            let grid = rows.map(|row| cols.map(|col| src[row * width + col]));
            out.push(median9(grid));
        }
    }
    Some(out)
}

impl Field {
    /// Fit a bounded, row-major, working-space RGB thumbnail of the entire source.
    /// Each dimension must be in 1..=256. Invalid or cancelled inputs return None.
    pub fn fit(
        width: usize,
        height: usize,
        weights: [f32; 3],
        samples: &[[f32; 3]],
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        if !(1..=LIMIT).contains(&width)
            || !(1..=LIMIT).contains(&height)
            || samples.len() != width * height
            || is_cancelled(cancel)
            || !samples.iter().flatten().all(|v| v.is_finite())
        {
            return None;
        }
        let samples: Vec<_> = samples.iter().map(|p| p.map(|v| v.clamp(0., 1.))).collect();
        let guide: Vec<_> = samples
            .iter()
            .copied()
            .map(|rgb| luminance(rgb, weights))
            .collect();
        let (air, confidence) = atmosphere(&samples, &guide, weights);
        let inverse_air = air.map(f32::recip);
        // Robust lower envelope of the local dark channel. Unlike a hard
        // patch minimum, one dark or hot sample has bounded influence.
        let minimum: Vec<_> = samples.iter().map(|&p| dark(p, inverse_air)).collect();
        let minimum = median3(&minimum, width, height, cancel)?;
        let radius = (width.max(height) / 40).max(1);
        let blur = |s: &[f32]| denoise::box_blur(s, width, height, radius, cancel);
        let mean = blur(&minimum)?;
        let squares: Vec<_> = minimum.iter().map(|v| v * v).collect();
        let second = blur(&squares)?;
        let prior: Vec<_> = mean
            .iter()
            .zip(second)
            .map(|(&m, m2)| {
                let spread = (m2 - m * m).max(0.).sqrt();
                (m - 1.15 * spread - 0.025).max(0.) * confidence
            })
            .collect();
        let mut veil =
            denoise::guided_filter(&guide, &prior, width, height, radius, 0.0025, cancel)?;
        for v in &mut veil {
            *v = (*v * 0.75).clamp(0., 0.48);
        }
        Some(Self {
            width,
            height,
            air,
            inverse_air,
            weights,
            inverse_luma: luminance(air, weights).recip(),
            veil,
        })
    }

    #[cfg(test)]
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Estimated atmospheric light in working-space RGB.
    #[cfg(test)]
    pub fn airlight(&self) -> [f32; 3] {
        self.air
    }

    #[inline]
    fn at(&self, [u, v]: [f32; 2]) -> f32 {
        let axis = |s: f32, n: usize| {
            let t = (s * n as f32 - 0.5).clamp(0., (n - 1) as f32);
            let i = t as usize;
            (i, (i + 1).min(n - 1), t - i as f32)
        };
        let (x0, x1, tx) = axis(u, self.width);
        let (y0, y1, ty) = axis(v, self.height);
        let row = |y: usize| {
            let a = self.veil[y * self.width + x0];
            a + (self.veil[y * self.width + x1] - a) * tx
        };
        let top = row(y0);
        top + (row(y1) - top) * ty
    }

    /// Apply once to a working-space RGB triple, before the highlight shoulder.
    /// Pass normalized sensor-ROI pixel centers and the signed slider amount
    /// (-100..=100), including any coverage-weighted local contributions.
    #[inline]
    pub fn apply(&self, uv: [f32; 2], rgb: [f32; 3], amount: f32) -> [f32; 3] {
        if amount == 0. || !amount.is_finite() {
            return rgb;
        }
        let strength = (amount * 0.01).clamp(-1., 1.);
        // The full-resolution signal always wins at slender foreground
        // branches and saturated skies, even if the coarse map missed them.
        let peak = rgb[0].max(rgb[1]).max(rgb[2]);
        let protect = 1.
            - smoothstep(
                0.66,
                0.95,
                peak.max(luminance(rgb, self.weights) * self.inverse_luma),
            );
        let prior = self.at(uv).min(0.72 * dark(rgb, self.inverse_air)) * protect;
        let gain = if strength > 0. {
            // J = (I - A(1-t))/t, expressed as I + (I-A)(1-t)/t.
            let loss = strength * prior;
            loss / (1. - loss)
        } else {
            // Add a modest veil even where the scene began clear.
            strength * (0.065 + 0.6 * prior)
        };
        std::array::from_fn(|i| rgb[i] + (rgb[i] - self.air[i]) * gain)
    }
}

#[cfg(test)]
mod median_tests {
    use super::median9;
    #[test]
    fn median_matches_the_fifth_sample_for_all_bipartitions() {
        // Any order error would survive splitting a window at some threshold.
        for bits in 0..512 {
            let mut values: [f32; 9] =
                std::array::from_fn(|i| if bits & (1 << i) == 0 { -0. } else { 0. });
            let rows = std::array::from_fn(|i| std::array::from_fn(|j| values[i * 3 + j]));
            let expected = *values.select_nth_unstable_by(4, f32::total_cmp).1;
            assert_eq!(median9(rows).to_bits(), expected.to_bits());
        }
    }
}
