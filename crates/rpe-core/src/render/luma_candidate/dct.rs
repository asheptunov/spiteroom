//! Overlapping orthonormal 8x8 DCT blocks. Estimate noise locally from
//! non-DC coefficients, then attenuate only small coefficients. A coherent
//! edge or line concentrates energy in a few large coefficients. The median
//! tolerates these outliers even where that structure dominates the variance.

use rayon::prelude::*;

const N: usize = 8;
const STEP: usize = N / 2;
pub(super) const SUPPORT: usize = N - 1;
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

// Reconstruct just the part to subtract. Keep the block mean and all
// coefficients above the upper knee. The linear ramp avoids threshold jumps.
fn residual(input: &Block, forward: &Block, inverse: &Block) -> Block {
    let mut freq = project(forward, &project(forward, input));
    let mut magnitudes = freq.map(|row| row.map(f32::abs));
    let ac = &mut magnitudes.as_flattened_mut()[1..];
    let median = *ac.select_nth_unstable_by(31, f32::total_cmp).1;
    // Median absolute deviation to sigma for zero-mean Gaussian noise.
    // Demosaic correlation makes this a robust scale proxy on real images.
    let sigma = (1.4826 * median).max(1e-8);
    freq[0][0] = 0.0;
    for c in freq.as_flattened_mut() {
        *c *= (3.5 - c.abs() / sigma).clamp(0.0, 1.0);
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
    amount: f32,
) {
    let height = camera.len() / width;
    let y: Vec<f32> = camera
        .par_iter()
        .map(|p| (red * p[0] + 2.0 * p[1] + blue * p[2]) * 0.25)
        .collect();
    let forward = basis();
    let inverse = std::array::from_fn(|i| std::array::from_fn(|j| forward[j][i]));
    // One full-resolution Y plane and a bounded strip per worker. Neighboring
    // strips recompute shared blocks so no threads accumulate to the same pixel.
    const ROWS: usize = 64;
    camera
        .par_chunks_mut(ROWS * width)
        .enumerate()
        .for_each(|(band, pixels)| {
            let top = band * ROWS;
            let rows = pixels.len() / width;
            let mut removed = vec![0.0; pixels.len()];
            for by in starts(origin.1 + top, rows) {
                for bx in starts(origin.0, width) {
                    let input = std::array::from_fn(|j| {
                        let sy =
                            (top as isize + by + j as isize).clamp(0, height as isize - 1) as usize;
                        std::array::from_fn(|i| {
                            let sx = (bx + i as isize).clamp(0, width as isize - 1) as usize;
                            y[sy * width + sx]
                        })
                    });
                    let delta = residual(&input, &forward, &inverse);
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
            // Subtract an equal neutralized-space delta to preserve chroma.
            for (p, delta) in pixels.iter_mut().zip(removed) {
                let d = delta * amount;
                p[0] = (p[0] - d / red).max(0.0);
                p[1] = (p[1] - d).max(0.0);
                p[2] = (p[2] - d / blue).max(0.0);
            }
        });
}
