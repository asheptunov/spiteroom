//! Overlapping orthonormal 8x8 DCT blocks. Estimate noise locally from
//! non-DC coefficients, then attenuate only small coefficients. A coherent
//! edge or line concentrates energy in a few large coefficients. The median
//! tolerates these outliers even where that structure dominates the variance.

use rayon::prelude::*;

#[path = "bayer.rs"]
mod bayer;
#[path = "midband.rs"]
mod midband;

use crate::render::{
    demosaic::Head, manual::Luminance, smoothstep, DecodedRaw, ProcessVersion, WorkingImage,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::render) enum Spectrum {
    White,
    Bayer,
    SixPixelBox,
    EdgeXTrans,
}

impl Spectrum {
    // Probe heads always use edge reconstruction, even with the switch off.
    pub(in crate::render) fn new(
        head: &WorkingImage,
        raw: &DecodedRaw,
        version: ProcessVersion,
    ) -> Self {
        if head.downsample == 1
            && version == ProcessVersion::V2
            && raw.metadata.cfa_dims() == (2, 2)
            && crate::render::demosaic::supported(&raw.metadata)
        {
            Self::Bayer
        } else if head.downsample != 1 || raw.metadata.cfa_dims() != (6, 6) {
            Self::White
        } else if matches!(head.demosaic, Head::Cached { edge: false, .. }) {
            Self::SixPixelBox
        } else if version == ProcessVersion::V2 {
            Self::EdgeXTrans
        } else {
            Self::White
        }
    }
}

const N: usize = 8;
const STEP: usize = N / 2;
pub(in crate::render) const SUPPORT: usize = N - 1;
pub(in crate::render) const WIDE_SUPPORT: usize = SUPPORT + STEP;
pub(in crate::render) const PLANE_SUPPORT: usize = SUPPORT + N;
type Block = [[f32; N]; N];

// Complementary overlap weights sum to one per axis. Tapering the edges of
// each reconstruction reduces blocking near high-contrast structures.
const WINDOW: [f32; N] = [0.125, 0.375, 0.625, 0.875, 0.875, 0.625, 0.375, 0.125];

fn basis() -> Block {
    std::array::from_fn(|k| {
        std::array::from_fn(|i| {
            let phase = std::f32::consts::PI * k as f32 * (i as f32 + 0.5) / N as f32;
            if k == 0 {
                (N as f32).sqrt().recip()
            } else {
                0.5 * phase.cos()
            }
        })
    })
}

// Matrix product A * B^T. Two applications give the separable transform.
#[inline]
fn project(a: &Block, b: &Block) -> Block {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| a[i].iter().zip(&b[j]).map(|(p, q)| p * q).sum())
    })
}

// The standard 6x6 demosaic averages overlapping neighborhoods. In one axis,
// output samples d pixels apart share (6-d)/6 of their input noise. Project
// that covariance onto each cosine and combine the two separable axes. This
// weights our median and threshold by expected noise at *each* frequency.
// A change to the demosaic kernel requires revisiting this model.
fn inverse_noise_scales(forward: &Block, box_demosaic: bool) -> Block {
    if !box_demosaic {
        return [[1.0; N]; N];
    }
    let scales = forward.map(|row| {
        let mut variance = 0.0;
        for (i, &a) in row.iter().enumerate() {
            for (j, &b) in row.iter().enumerate() {
                let overlap = 6usize.saturating_sub(i.abs_diff(j)) as f32 / 6.0;
                variance += a * b * overlap;
            }
        }
        variance.sqrt().recip()
    });
    scales.map(|a| scales.map(|b| a * b))
}

// The 9×9 tent in the X-Trans reconstruction correlates otherwise
// independent samples in quiet regions. Its power concentrates in the
// lowest eight AC terms (wavelengths of roughly six pixels and up).
// The same head switches back to directional interpolation on detail,
// so applying a fixed noise spectrum to every block would erase texture.
fn flat_weight(freq: &Block, sigma: f32, limit: f32) -> f32 {
    let mut energy = 0.;
    for (j, row) in freq[..3].iter().enumerate() {
        for &value in &row[usize::from(j == 0)..3] {
            energy += value * value;
        }
    }
    let rms = (energy * 0.125).sqrt();
    // Independent noise gives a ratio near one. Applying the 9×9 tent
    // to independent noise puts typical ratios near 30 and most between
    // 10 and 50. Use soft bounds because interpolation also mixes in
    // directional samples. Smooth noise spreads
    // energy across these modes, while a pure ramp or grating drives
    // the AC median towards zero. Taper out at both extremes.
    let ratio = rms / sigma;
    let correlated = smoothstep(4., 10., ratio) * (1. - smoothstep(40., 64., ratio));
    correlated * (1. - smoothstep(limit, 2. * limit, rms))
}

// Sample the same support as wide_delta. A dark patch of correlated noise
// can have as much low-frequency power as a faint weave. Check its gradients
// in nine cells: a dominant direction indicates texture or a lighting ramp.
fn shadow_weight(y: &[f32], width: usize, x: usize, row: usize, limit: f32) -> f32 {
    // Symmetric positions about the block center, spanning twelve pixels.
    let offsets = [0, 4, 7, 11];
    let grid = offsets.map(|j| offsets.map(|i| y[(row + j) * width + x + i]));
    let mut energy = 0.;
    let (mut xx, mut yy, mut xy) = (0., 0., 0.);
    for (j, pair) in grid.windows(2).enumerate() {
        for (i, line) in grid.iter().enumerate() {
            energy += (pair[0][i] - pair[1][i]).powi(2);
            energy += (line[j] - line[j + 1]).powi(2);
        }
        for i in 0..3 {
            // Diagonal differences give orthogonal gradient components.
            let u = pair[0][i] - pair[1][i + 1];
            let v = pair[0][i + 1] - pair[1][i];
            xx += u * u;
            yy += v * v;
            xy += u * v;
        }
    }
    // Mean squared gradient sums over twelve pairs in each direction.
    let rms = (energy / 12.).sqrt() / limit;
    // Fade out for near-uniform patches and high-contrast structure.
    let strength = smoothstep(0.25, 0.45, rms) * (1. - smoothstep(0.8, 1.2, rms));
    // Normalized eigenvalue gap of the gradient structure tensor.
    let coherence = ((xx - yy).powi(2) + 4. * xy * xy).sqrt() / (xx + yy).max(1e-16);
    strength * (1. - smoothstep(0.25, 0.55, coherence))
}

// The first pass shrinks AC coefficients but each 8×8 mean still carries
// correlated noise. Compare it to four adjacent 4×4 means centered six
// pixels away. Symmetric taps cancel linear ramps. Reject the whole
// correction when even one neighbor crosses a visible edge.
fn wide_delta(
    y: &[f32],
    width: usize,
    left: isize,
    top: isize,
    mean: f32,
    limit: f32,
) -> (f32, f32) {
    let margin = STEP as isize;
    let end = (N + STEP) as isize;
    if left < margin
        || top < margin
        || left + end > width as isize
        || top + end > (y.len() / width) as isize
    {
        return (0., 0.);
    }
    let square = |x: isize, row: isize| {
        let first = row as usize * width + x as usize;
        let mut sum = 0.;
        for j in 0..STEP {
            let start = first + j * width;
            sum += y[start..start + STEP].iter().sum::<f32>();
        }
        sum / (STEP * STEP) as f32
    };
    let x = left + margin / 2;
    let row = top + margin / 2;
    let d = (N + STEP) as isize / 2;
    let neighbors = [
        square(x - d, row),
        square(x + d, row),
        square(x, row - d),
        square(x, row + d),
    ];
    let peak = neighbors
        .iter()
        .map(|v| (v - mean).abs())
        .fold(0., f32::max);
    let gain = 1. - smoothstep(0.5 * limit, limit, peak);
    // Apply the extra attenuation only in deep shadows. Stop at 5%
    // linear luminance and retain the same rejection near edges.
    let shadow = if mean < 0.05 && gain > 0. {
        let weight = shadow_weight(y, width, left as usize - 2, top as usize - 2, limit);
        weight * (1. - smoothstep(0.015, 0.05, mean)) * gain
    } else {
        0.
    };
    (gain * (mean - neighbors.iter().sum::<f32>() * 0.25), shadow)
}

// Reconstruct just the part to subtract. The basic filter keeps the mean and
// coefficients above the upper knee. The linear ramp avoids threshold jumps.
fn residual(
    input: &Block,
    forward: &Block,
    inverse: &Block,
    scales: &Block,
    knees: &Block,
    (flat_strength, bayer_strength): (f32, f32),
    area: midband::Neighborhood<'_>,
) -> Block {
    let mut freq = project(forward, &project(forward, input));
    let mut magnitudes: Block =
        std::array::from_fn(|j| std::array::from_fn(|i| freq[j][i].abs() * scales[j][i]));
    let ac = &mut magnitudes.as_flattened_mut()[1..];
    let median = *ac.select_nth_unstable_by(31, f32::total_cmp).1;
    // Median absolute deviation to sigma for zero-mean Gaussian noise.
    // Demosaic correlation makes this a robust scale proxy on real images.
    let sigma = (1.4826 * median).max(1e-8);
    let original_dc = freq[0][0];
    let bayer_dc = if bayer_strength > 0. {
        bayer_strength * bayer::correction(&area, &freq, sigma)
    } else {
        0.
    };
    let (gain, dc, shadow, plane) = if flat_strength > 0. {
        // The DC coefficient is eight times mean linear luminance.
        // Allow some read noise near black and shot noise in brighter regions.
        let mean = freq[0][0] * 0.125;
        let limit = 0.0005 + 0.009 * mean.clamp(0., 1.).sqrt();
        let gain = flat_strength * flat_weight(&freq, sigma, limit);
        let (dc, shadow) = if gain > 0. {
            wide_delta(area.y, area.width, area.left, area.top, mean, limit)
        } else {
            (0., 0.)
        };
        (gain, 8. * dc, shadow, area.fit(mean, limit, flat_strength))
    } else {
        (0., 0., 0., None)
    };
    freq[0][0] = 0.0;
    let low = [(0, 1), (1, 0), (1, 1)].map(|(j, i)| (j, i, freq[j][i]));
    for ((c, weight), knee) in freq
        .as_flattened_mut()
        .iter_mut()
        .zip(scales.as_flattened())
        .zip(knees.as_flattened())
    {
        *c *= (knee - c.abs() * weight / sigma).clamp(0.0, 1.0);
    }
    freq[0][0] = bayer_dc;
    if gain > 0. {
        // A shift in DC passes through the same overlap windows as the
        // other coefficients. Keep the fine band unchanged.
        freq[0][0] = (0.8 + 0.2 * shadow) * gain * dc;
        // Use the first horizontal, vertical and diagonal modes only.
        // Including the second harmonic attenuates fine, low-contrast
        // gratings. Shrink just what the original filter left.
        for (j, i, input) in low {
            let removed = &mut freq[j][i];
            *removed += (0.32 + 0.56 * shadow) * gain * (input - *removed);
        }
    }
    if let Some(plane) = plane {
        plane.subtract(&mut freq, original_dc, low);
    }
    project(inverse, &project(inverse, &freq))
}

// Anchor patches to the entire sensor ROI. Include every block overlapping
// this band, even when the requested crop starts off the block grid.
fn starts(origin: usize, length: usize) -> impl Iterator<Item = isize> {
    let first = -((origin % STEP + STEP) as isize);
    (first..length as isize).step_by(STEP)
}

pub(super) fn smooth(
    camera: &mut [[f32; 3]],
    width: usize,
    origin: (usize, usize),
    [red, blue]: [f32; 2],
    controls: Luminance,
    spectrum: Spectrum,
) {
    let y: Vec<f32> = camera
        .par_iter()
        .map(|p| (red * p[0] + 2.0 * p[1] + blue * p[2]) * 0.25)
        .collect();
    let removed =
        correction(&y, width, origin, controls, spectrum, None).expect("uncancelled comparison");
    camera.par_iter_mut().zip(removed).for_each(|(p, d)| {
        p[0] = (p[0] - d / red).max(0.0);
        p[1] = (p[1] - d).max(0.0);
        p[2] = (p[2] - d / blue).max(0.0);
    });
}

/// One scalar delta per pixel. The source head remains immutable and its
/// full-resolution RGB samples need not be copied for each local mask.
pub(in crate::render) fn correction(
    y: &[f32],
    width: usize,
    origin: (usize, usize),
    controls: Luminance,
    spectrum: Spectrum,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Option<Vec<f32>> {
    let height = y.len() / width;
    let forward = basis();
    let box_demosaic = spectrum == Spectrum::SixPixelBox;
    let strength = smoothstep(0.60, 1.0, controls.amount)
        * (1. - controls.contrast)
        * (1. - controls.detail.max(0.));
    let flat_strength = match spectrum {
        Spectrum::EdgeXTrans => (strength, 0.),
        Spectrum::Bayer if controls.smooth_bayer_shadows => (0., strength),
        _ => (0., 0.),
    };
    let scales = inverse_noise_scales(&forward, box_demosaic);
    // Ease in extra blending near zero. Reserve the upper half for outliers.
    let amount = controls.amount;
    let blend = amount + 0.35 * (1.0 - amount) * smoothstep(0.0, 0.25, amount);
    let knee = if box_demosaic {
        3.5
    } else {
        3.5 + 1.2 * smoothstep(0.5, 1.0, amount)
    };
    // Contrast retains wavelengths of at least eight pixels, Detail the rest.
    // Neither affects the noise estimate or the input block mean.
    let knees: Block = std::array::from_fn(|j| {
        std::array::from_fn(|i| {
            let retention = if i * i + j * j <= 4 {
                controls.contrast
            } else {
                controls.detail
            };
            knee - (knee - 1.5) * retention
        })
    });
    let inverse = std::array::from_fn(|i| std::array::from_fn(|j| forward[j][i]));
    // One full-resolution Y plane and a bounded strip per worker. Neighboring
    // strips recompute shared blocks so no threads accumulate to the same pixel.
    const ROWS: usize = 64;
    let mut result = vec![0.; y.len()];
    result
        .par_chunks_mut(ROWS * width)
        .enumerate()
        .try_for_each(|(band, removed)| {
            let top = band * ROWS;
            let rows = removed.len() / width;
            for by in starts(origin.1 + top, rows) {
                if crate::render::is_cancelled(cancel) {
                    return None;
                }
                for bx in starts(origin.0, width) {
                    let input = std::array::from_fn(|j| {
                        let sy =
                            (top as isize + by + j as isize).clamp(0, height as isize - 1) as usize;
                        std::array::from_fn(|i| {
                            let sx = (bx + i as isize).clamp(0, width as isize - 1) as usize;
                            y[sy * width + sx]
                        })
                    });
                    let delta = residual(
                        &input,
                        &forward,
                        &inverse,
                        &scales,
                        &knees,
                        flat_strength,
                        midband::Neighborhood {
                            y,
                            width,
                            left: bx,
                            top: top as isize + by,
                            enabled: controls.smooth_mottling,
                        },
                    );
                    for (j, line) in delta.iter().enumerate() {
                        let r = (by + j as isize) as usize;
                        if r >= rows {
                            continue;
                        }
                        for (i, value) in line.iter().enumerate() {
                            let col = (bx + i as isize) as usize;
                            if col < width {
                                removed[r * width + col] += value * WINDOW[i] * WINDOW[j];
                            }
                        }
                    }
                }
            }
            for delta in removed {
                *delta *= blend;
            }
            Some(())
        })?;
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_weight_rejects_directional_texture_and_brighter_patches() {
        let limit = 0.001;
        let mean = 0.01;
        let mut y = [mean; 256];
        assert_eq!(wide_delta(&y, 16, 4, 4, mean, limit).1, 0.);
        // A weak, isolated fluctuation has no preferred direction.
        y[6 * 16 + 6] += limit;
        assert!(wide_delta(&y, 16, 4, 4, mean, limit).1 > 0.9);
        let brighter = y.map(|v| v + 0.05);
        assert_eq!(wide_delta(&brighter, 16, 4, 4, mean + 0.05, limit).1, 0.);
        // Repeating it as a line produces coherent gradients.
        for row in y.chunks_exact_mut(16) {
            row[6] = mean + 0.5 * limit;
        }
        assert_eq!(wide_delta(&y, 16, 4, 4, mean, limit).1, 0.);
    }

    #[test]
    fn wide_correction_cancels_ramps_and_rejects_one_sided_edges() {
        let ramp: Vec<_> = (0..256)
            .map(|i| (i % 16 + 3 * (i / 16)) as f32 / 4096.)
            .collect();
        assert_eq!(wide_delta(&ramp, 16, 4, 4, 30. / 4096., 0.1).0, 0.);
        let mut y = [0.; 256];
        let shift = 1. / 4096.;
        for row in y.chunks_exact_mut(16).skip(4).take(8) {
            row[4..12].fill(shift);
        }
        assert_eq!(wide_delta(&y, 16, 4, 4, shift, 0.001).0, shift);
        // Never invent a continuation beyond the frame.
        for (x, row) in [(3, 4), (4, 3), (5, 4), (4, 5)] {
            assert_eq!(wide_delta(&y, 16, x, row, shift, 0.001).0, 0.);
        }
        for row in y.chunks_exact_mut(16) {
            row[12..].fill(0.25);
        }
        assert_eq!(wide_delta(&y, 16, 4, 4, shift, 0.001).0, 0.);
    }
}
