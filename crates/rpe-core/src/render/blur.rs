//! Separable sharpening blur. Visit contiguous pixels for each tap, keeping
//! each pixel's additions in the original left-to-right and top-to-bottom order.
use super::{gaussian_half_width, is_cancelled, AtomicBool};
use rayon::prelude::*;

pub(super) fn kernel(sigma: f32) -> Vec<f32> {
    let radius = gaussian_half_width(sigma);
    let half = radius as i64;
    let mut kernel: Vec<f32> = (-half..=half)
        .map(|k| (-((k * k) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let norm: f32 = kernel.iter().sum();
    for wt in &mut kernel {
        *wt /= norm;
    }
    kernel
}

pub(super) fn gaussian_blur(
    src: &[f32],
    w: usize,
    h: usize,
    sigma: f32,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    if is_cancelled(cancel) {
        return None;
    }
    let kernel = kernel(sigma);
    let radius = kernel.len() / 2;

    let mut tmp = vec![0.; w * h];
    tmp.par_chunks_mut(w)
        .zip(src.par_chunks(w))
        .try_for_each(|(row, input)| {
            if is_cancelled(cancel) {
                return None;
            }
            for (k, &wt) in kernel.iter().enumerate() {
                // Clamp entire spans at either end, even for crops narrower than the kernel.
                let left = radius.saturating_sub(k).min(w);
                let right = k.saturating_sub(radius).min(w);
                for v in &mut row[..left] {
                    *v += input[0] * wt;
                }
                for (v, &s) in row[left..w - right].iter_mut().zip(&input[right..]) {
                    *v += s * wt;
                }
                for v in &mut row[w - right..] {
                    *v += input[w - 1] * wt;
                }
            }
            Some(())
        })?;
    let mut out = vec![0.; w * h];
    out.par_chunks_mut(w).enumerate().try_for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return None;
        }
        for (k, &wt) in kernel.iter().enumerate() {
            let start = (y + k).saturating_sub(radius).min(h - 1) * w;
            for (v, &s) in row.iter_mut().zip(&tmp[start..start + w]) {
                *v += s * wt;
            }
        }
        Some(())
    })?;
    (!is_cancelled(cancel)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_matches_per_sample_clamping_even_on_narrow_crops() {
        for (w, h) in [(1, 1), (1, 29), (3, 2), (17, 1), (127, 51)] {
            let src: Vec<_> = (0..w * h)
                .map(|i| ((i * 31) % 67) as f32 / 39. - 0.5)
                .collect();
            for sigma in [0.25, 0.5, 1.333, 3., 5.] {
                let half = gaussian_half_width(sigma) as i64;
                let kernel: Vec<f32> = (-half..=half)
                    .map(|k| (-((k * k) as f32) / (2.0 * sigma * sigma)).exp())
                    .collect();
                let norm: f32 = kernel.iter().sum();
                let pass = |data: &[f32], vertical: bool| -> Vec<_> {
                    (0..w * h)
                        .map(|i| {
                            let mut acc = 0.;
                            for (k, &v) in kernel.iter().enumerate() {
                                let shift = |x: usize, n: usize| {
                                    (x as i64 + k as i64 - half).clamp(0, n as i64 - 1) as usize
                                };
                                let j = if vertical {
                                    shift(i / w, h) * w + i % w
                                } else {
                                    i / w * w + shift(i % w, w)
                                };
                                acc += data[j] * (v / norm);
                            }
                            acc
                        })
                        .collect()
                };
                let expected = pass(&pass(&src, false), true);
                let actual = gaussian_blur(&src, w, h, sigma, None).unwrap();
                assert_eq!(actual, expected);
            }
        }
        assert!(gaussian_blur(&[1.], 1, 1, 1., Some(&AtomicBool::new(true))).is_none());
    }
}
