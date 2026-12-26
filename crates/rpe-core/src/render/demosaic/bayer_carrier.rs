//! Remove the Bayer mosaic's own pattern from interpolated brightness (#715).
//!
//! A Bayer sensor records color as a pattern that alternates every pixel. What
//! interpolation leaves of it looks like one-pixel lines and dots, mostly
//! vertical and horizontal, and sharpening makes them stand out. The pattern
//! sits at known frequencies: half a cycle per pixel across, down, and both.
//! Subtract brightness there and keep color differences unchanged.

const REACH: usize = 4;
/// Finished pixels needed on each side of the output.
pub(super) const MARGIN: usize = REACH + POOL;
const TAPS: usize = 2 * REACH + 1;
/// Neighbors on each side whose pattern strength is averaged.
const POOL: usize = 2;
/// Width of the removed bands and the strength of the diagonal one, fitted to
/// reference renders of three photos and checked on each one in turn.
const WIDTH: f32 = 0.11;
const DIAGONAL: f32 = 0.95;
/// Patterns up to this share of the raw noise variance are removed in full.
/// Higher values start to flatten real one-pixel detail.
const LIMIT: f32 = 0.25;

/// A smoothing kernel, and the same kernel moved to alternate pixels.
fn kernels() -> ([f32; TAPS], [f32; TAPS]) {
    let sigma = 1. / (std::f32::consts::TAU * WIDTH);
    let mut low: [f32; TAPS] =
        std::array::from_fn(|k| (-0.5 * ((k as f32 - REACH as f32) / sigma).powi(2)).exp());
    let total: f32 = low.iter().sum();
    low = low.map(|v| v / total);
    let mut alternate = low;
    alternate
        .iter_mut()
        .skip(1)
        .step_by(2)
        .for_each(|v| *v = -*v);
    // Flat areas must come through unchanged.
    let rest: f32 = alternate.iter().sum();
    for (a, l) in alternate.iter_mut().zip(low) {
        *a -= rest * l;
    }
    (low, alternate)
}

/// Mirror `at` into `lo..hi` around the edge samples, which keeps its parity.
fn mirror(at: usize, lo: usize, hi: usize) -> usize {
    let at = if at < lo { 2 * lo - at } else { at };
    let at = if at >= hi {
        (2 * (hi - 1)).saturating_sub(at)
    } else {
        at
    };
    at.clamp(lo, hi - 1)
}

/// How far each pixel's pattern can be put down to noise and leftovers of the
/// mosaic, from 1 in noise to 0 in clear one-pixel detail such as feather barbs.
/// `expected` is the variance of the noise in brightness units.
fn noise_share(energy: f32, expected: f32) -> f32 {
    (LIMIT * expected / energy.max(1e-12)).min(1.)
}

/// The pattern in each of the band's `w` output columns and `rows`, with `POOL`
/// more on each side. `luma` returns brightness at a column and row counted from
/// `MARGIN` before the output. Only `(left, right, top, bottom)` holds pixels.
pub(super) fn pattern(
    luma: impl Fn(usize, usize) -> f32,
    (left, right, top, bottom): (usize, usize, usize, usize),
    (w, rows): (usize, usize),
) -> Vec<f32> {
    let (low, alternate) = kernels();
    let columns: Vec<usize> = (0..w + 2 * (REACH + POOL))
        .map(|u| mirror(u, left, right))
        .collect();
    let w = w + 2 * POOL;
    let rows = rows + 2 * POOL;
    let (mut row, mut smooth, mut change) = (vec![0.; columns.len()], vec![0.; w], vec![0.; w]);
    let mut out = vec![0.0f32; rows * w];
    for v in 0..rows + 2 * REACH {
        let y = mirror(v, top, bottom);
        for (value, u) in row.iter_mut().zip(&columns) {
            *value = luma(*u, y);
        }
        for ((s, c), around) in smooth.iter_mut().zip(&mut change).zip(row.windows(TAPS)) {
            (*s, *c) = (0., 0.);
            for ((value, l), a) in around.iter().zip(low).zip(alternate) {
                *s += l * value;
                *c += a * value;
            }
        }
        for target in v.saturating_sub(2 * REACH)..rows.min(v + 1) {
            let k = v - target;
            let (from_smooth, from_change) = (alternate[k], low[k] + DIAGONAL * alternate[k]);
            let line = &mut out[target * w..(target + 1) * w];
            for ((o, s), c) in line.iter_mut().zip(&smooth).zip(&change) {
                *o += from_smooth * s + from_change * c;
            }
        }
    }
    out
}

/// Weigh the pattern by how much of it noise explains, dropping the margin.
pub(super) fn weigh(
    pattern: &[f32],
    (w, rows): (usize, usize),
    expected: impl Fn(usize, usize) -> f32,
) -> Vec<f32> {
    let pitch = w + 2 * POOL;
    let mut out = vec![0.; w * rows];
    let mut columns = vec![0.0f32; pitch];
    for (v, line) in out.chunks_mut(w).enumerate() {
        columns.fill(0.);
        for row in pattern[v * pitch..(v + 2 * POOL + 1) * pitch].chunks(pitch) {
            for (c, p) in columns.iter_mut().zip(row) {
                *c += p * p;
            }
        }
        for (u, value) in line.iter_mut().enumerate() {
            let energy =
                columns[u..u + 2 * POOL + 1].iter().sum::<f32>() / (2 * POOL + 1).pow(2) as f32;
            *value = pattern[(v + POOL) * pitch + u + POOL] * noise_share(energy, expected(u, v));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 40;
    const H: usize = 32;

    /// What is removed when noise of variance `noise` is expected.
    fn run(image: impl Fn(usize, usize) -> f32, noise: f32) -> Vec<f32> {
        let luma = |u: usize, v: usize| image(u - MARGIN, v - MARGIN);
        let found = pattern(luma, (MARGIN, MARGIN + W, MARGIN, MARGIN + H), (W, H));
        weigh(&found, (W, H), |_, _| noise)
    }

    #[test]
    fn mosaic_patterns_are_removed_right_up_to_the_edges() {
        let sign = |n: usize| if n.is_multiple_of(2) { 0.1 } else { -0.1 };
        for (name, wave, kept) in [
            ("columns", (|x, _| x) as fn(usize, usize) -> usize, 0.),
            ("rows", |_, y| y, 0.),
            ("checkerboard", |x, y| x + y, 0.05),
        ] {
            let out = run(|x, y| 0.4 + sign(wave(x, y)), 1.);
            for (i, removed) in out.iter().enumerate() {
                let left = sign(wave(i % W, i / W)) - removed;
                assert!(left.abs() < 0.1 * kept + 0.001, "{name} at {i}: {left}");
            }
        }
    }

    #[test]
    fn flat_areas_and_ordinary_detail_are_kept() {
        assert!(run(|_, _| 0.7, 1.).iter().all(|v| v.abs() < 1e-6));
        // 5 px waves across, down and diagonally lose less than 3%. Mirroring
        // bends a wave at the border, so leave that out.
        for (a, b) in [(1., 0.), (0., 1.), (0.7, 0.7)] {
            let out = run(
                |x, y| 0.1 * (std::f32::consts::TAU * (a * x as f32 + b * y as f32) / 5.).sin(),
                1.,
            );
            let inner = |i: usize| (6..W - 6).contains(&(i % W)) && (6..H - 6).contains(&(i / W));
            let kept = out.iter().enumerate().filter(|(i, _)| inner(*i));
            let peak = kept.fold(0.0f32, |m, (_, v)| m.max(v.abs()));
            assert!(peak < 0.003, "({a}, {b}) lost {peak}");
        }
    }

    #[test]
    fn one_pixel_detail_well_above_the_noise_is_kept() {
        let barbs = |x: usize, _| if x.is_multiple_of(2) { 0.5 } else { 0.3 };
        let peak = |noise| run(barbs, noise).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak(1e-5) < 0.001, "clean detail lost {}", peak(1e-5));
        assert!(peak(0.1) > 0.095, "noise kept {}", peak(0.1));
    }
}
