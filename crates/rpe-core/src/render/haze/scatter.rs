//! Dehaze of V2.2. One haze color and one small map describe the whole photo.
//! Adding haze mixes that color into the scene before the tone curve. Clearing
//! undoes a part of the same mix. `docs/spatial-haze.md` explains the model.
use super::{denoise, is_cancelled, AtomicBool};

pub(super) type Rgb = [f32; 3];

/// Brightest scene value that can set the haze color. Clipped highlights
/// would otherwise make the haze much brighter than any real one.
const WHITE: f32 = 1.4;
/// Haze depth at -100 where the darkest channel is as bright as the haze.
const DEPTH: f32 = 4.9;
/// Photos with a wide range of brightness get deeper haze.
const RANGE_GAIN: f32 = 0.19;
/// Depth that +100 clears, for the same map value, and its limit.
const CLEAR: f32 = 0.86;
const MAX_CLEAR: f32 = 1.3;
/// Smoothness of the map. Higher values follow fewer edges.
const EDGE: f32 = 0.03;

fn luminance(rgb: Rgb, weights: Rgb) -> f32 {
    weights[0] * rgb[0] + weights[1] * rgb[1] + weights[2] * rgb[2]
}

/// `exp(-t)` for `t >= 0` from basic arithmetic only. The library function
/// rounds differently on Windows and Linux, which would change saved edits.
#[inline]
fn decay(t: f32) -> f32 {
    let x = t * (1. / 64.);
    let mut v = 1. / (1. + x * (1. + x * (0.5 + x * (1. / 6.))));
    for _ in 0..6 {
        v *= v;
    }
    v
}

/// Share of the full haze depth at a negative slider amount from 0 to 1. It
/// grows as `exp(2 * amount)`, so -50 adds about a quarter of the depth.
#[inline]
fn share(strength: f32) -> f32 {
    const FULL: f32 = 6.389_056; // exp(2) - 1
    (1. / decay(2. * strength) - 1.) * (1. / FULL)
}

/// The darkest value among each cell and its neighbors. This removes thin
/// bright twigs and glints, which are never haze.
fn erode(src: &[f32], width: usize, height: usize) -> Vec<f32> {
    let around = |i: usize, n: usize| i.saturating_sub(1)..=(i + 1).min(n - 1);
    (0..width * height)
        .map(|i| {
            around(i / width, height)
                .flat_map(|y| around(i % width, width).map(move |x| src[y * width + x]))
                .fold(f32::INFINITY, f32::min)
        })
        .collect()
}

/// Estimate haze from the brightest half percent of broad, smooth areas.
/// Rank by the local dark channel, then average the original colors.
fn haze_color(
    cells: &[Rgb],
    width: usize,
    height: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Rgb> {
    let darkest: Vec<_> = cells.iter().map(|c| c[0].min(c[1]).min(c[2])).collect();
    // Two 3×3 minima give a 5×5 footprint. Smoothing the minima favors
    // extended bright regions over small glints or gaps between branches.
    let darkest = erode(&erode(&darkest, width, height), width, height);
    let score = denoise::box_blur(&darkest, width, height, 2, cancel)?;
    // Include every tie so a flat region cannot favor the last scanline.
    let count = (cells.len() / 200).max(1);
    let mut ranked = score.clone();
    let cutoff = *ranked
        .select_nth_unstable_by(cells.len() - count, f32::total_cmp)
        .1;
    let mut sum = [0_f64; 3];
    let mut n = 0;
    for (&cell, rank) in cells.iter().zip(score) {
        if rank >= cutoff {
            for c in 0..3 {
                sum[c] += f64::from(cell[c]);
            }
            n += 1;
        }
    }
    Some(sum.map(|v| ((v / f64::from(n)) as f32).clamp(0.02, WHITE)))
}

#[derive(Debug)]
pub(super) struct Scatter {
    width: usize,
    height: usize,
    /// Haze color, in the units of the pixels passed to `apply`.
    color: Rgb,
    weights: Rgb,
    inverse_luma: f32,
    /// The map is `slope * guide + offset`, where the guide is the square
    /// root of a pixel's luminance relative to the haze color.
    /// The last two entries hold the change in slope and offset with
    /// weaker edge guidance. Cache both so masks can vary the amount.
    map: Vec<[f32; 4]>,
    depth: f32,
    clear_bias: f32,
    /// How far a channel brighter than the haze can fall toward it.
    highlight_mix: f32,
}

impl Scatter {
    /// `cells` are row-major means over the complete source. `unit` converts
    /// their values to the exposure at which the constants above were fitted.
    pub(super) fn fit(
        width: usize,
        height: usize,
        weights: Rgb,
        cells: &[Rgb],
        unit: f32,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let valid = unit.is_normal() && unit > 0. && !cells.is_empty();
        if !valid || cells.len() != width * height || is_cancelled(cancel) {
            return None;
        }
        if !cells.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let cells: Vec<Rgb> = cells
            .iter()
            .map(|c| c.map(|v| (v * unit).clamp(0., WHITE)))
            .collect();
        let color = haze_color(&cells, width, height, cancel)?;
        let luma = luminance(color, weights);

        let light: Vec<_> = cells
            .iter()
            .map(|&c| luminance(c, weights).max(0.).sqrt())
            .collect();
        let n = light.len() as f32;
        let mean = light.iter().sum::<f32>() / n;
        let spread = (light.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt();
        let range = ((spread - 0.2) / 0.12).clamp(-2., 2.) * RANGE_GAIN;
        // Both branches use `decay`, which takes no negative input.
        let gain = if range < 0. {
            decay(-range)
        } else {
            1. / decay(range)
        };

        let guide: Vec<_> = light
            .iter()
            .map(|v| (v / luma.sqrt()).min(1.5f32.sqrt()))
            .collect();
        let ratio: Vec<_> = cells
            .iter()
            .map(|c| (c[0] / color[0]).min(c[1] / color[1]).min(c[2] / color[2]))
            .collect();
        let ratio: Vec<_> = erode(&ratio, width, height)
            .into_iter()
            .map(|v| v.min(1.5).sqrt())
            .collect();
        // A uniform dark channel is a weak cue for clearing. Limit the
        // influence of scene variation to ten percent in either direction.
        let ratio_mean = ratio.iter().sum::<f32>() / n;
        let variance = ratio.iter().map(|v| (v - ratio_mean).powi(2)).sum::<f32>() / n;
        let clear_bias = (variance.sqrt() - 0.17).clamp(-0.1, 0.1);
        // A dark subject against a dim sky picks up the sky color
        // along its silhouette. Increase the regularizer from EDGE
        // at 1/4 luminance to 3 * EDGE at 1/12 and below.
        let dim = ((0.25 - luma) * 6.).clamp(0., 1.);
        let radius = (width.max(height) / 20).max(1);
        let blur = |v: Vec<f32>| denoise::box_blur(&v, width, height, radius, cancel);
        let mean_guide = blur(guide.clone())?;
        let mean_ratio = blur(ratio.clone())?;
        let square = blur(guide.iter().map(|v| v * v).collect())?;
        let product = blur(guide.iter().zip(&ratio).map(|(a, b)| a * b).collect())?;
        let map = (0..cells.len())
            .map(|i| {
                let (g, r) = (mean_guide[i], mean_ratio[i]);
                let var = (square[i] - g * g).max(0.) + EDGE;
                let slope = (product[i] - g * r) / var;
                let delta = slope * (var / (var + 2. * EDGE * dim) - 1.);
                [slope, r - slope * g, delta, -delta * g]
            })
            .collect();
        Some(Self {
            width,
            height,
            color: color.map(|v| v / unit),
            weights,
            inverse_luma: unit / luma,
            map,
            clear_bias,
            depth: DEPTH * gain,
            // Fade the signed blend from full at 0.25 to none at 0.5.
            // Bright atmospheric estimates otherwise flatten glints in
            // backlit scenes. Like the map, use pre-exposure luminance.
            highlight_mix: ((0.5 - luma) * 4.).clamp(0., 1.),
        })
    }

    #[inline]
    fn at(&self, [u, v]: [f32; 2]) -> [f32; 4] {
        let axis = |s: f32, n: usize| {
            let t = (s * n as f32 - 0.5).clamp(0., (n - 1) as f32);
            let i = t as usize;
            (i, (i + 1).min(n - 1), t - i as f32)
        };
        let (x0, x1, tx) = axis(u, self.width);
        let (y0, y1, ty) = axis(v, self.height);
        let mix = |a: [f32; 4], b: [f32; 4], t: f32| [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t);
        let row = |y: usize| {
            let row = &self.map[y * self.width..][..self.width];
            mix(row[x0], row[x1], tx)
        };
        mix(row(y0), row(y1), ty)
    }

    /// Apply the signed slider amount to one linear pixel. `uv` is its
    /// position in the complete source, from 0 to 1.
    #[inline]
    pub(super) fn apply(&self, uv: [f32; 2], rgb: Rgb, amount: f32) -> Rgb {
        if amount == 0. || !amount.is_finite() {
            return rgb;
        }
        // Divide when clearing so a full mask at +50 (50 * 1.2) and
        // global +60 round to the same strength. Keep the veil unchanged.
        let strength = if amount > 0. {
            (amount / 100.).min(1.)
        } else {
            (-amount * 0.01).min(1.)
        };
        let [slope, offset, slope_delta, offset_delta] = self.at(uv);
        let light = (luminance(rgb, self.weights) * self.inverse_luma).clamp(0., 1.5);
        let guide = light.sqrt();
        let base = slope * guide + offset;
        // Only increase the veil on the dark side. Reducing it on the
        // bright side could reverse a glint near -100 or in a mask feather.
        let map = if amount < 0. {
            base + strength * strength * (slope_delta * guide + offset_delta).max(0.)
        } else {
            base
        }
        .clamp(0., 1.5);
        let map = map * map;
        // Clearing only affects channels below the haze color. When
        // adding haze under a dim sky, also lower brighter channels so
        // the sunlit parts of a branch do not stay orange.
        let missing: Rgb = std::array::from_fn(|i| (self.color[i] - rgb[i]).max(0.));
        if amount < 0. {
            let haze = 1. - decay(self.depth * map * share(strength));
            return std::array::from_fn(|i| {
                let diff = self.color[i] - rgb[i];
                rgb[i] + haze * (missing[i] + self.highlight_mix * diff.min(0.))
            });
        }
        // Clear less in shallow regions and more in dense haze. Apply
        // the same cap at all slider positions, including mask feathers.
        let depth = CLEAR * map * (1. + self.clear_bias + 0.25 * (map - 0.35));
        let gain = 1. / decay(strength * depth.min(MAX_CLEAR)) - 1.;
        std::array::from_fn(|i| (rgb[i] - gain * missing[i]).max(rgb[i].min(0.)))
    }
}

#[cfg(test)]
#[path = "scatter_tests.rs"]
mod tests;
