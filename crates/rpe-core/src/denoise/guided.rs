//! Guided filtering for one plane or two chroma planes sharing luminance.
use super::{is_cancelled, radius::fractional_box, AtomicBool, DenoisePlanes};

/// He et al.'s guided filter fits a local linear model per source plane.
/// Only the mean and second moment of the guide are source-independent.
/// Keep them for this call, never in the retained native guide or cache.
struct Guide<'a> {
    pixels: &'a [f32],
    mean: Vec<f32>,
    second: Vec<f32>,
    w: usize,
    h: usize,
    radius: f32,
    eps: f32,
    cancel: Option<&'a AtomicBool>,
}

fn product(x: &[f32], y: &[f32], cancel: Option<&AtomicBool>) -> Option<Vec<f32>> {
    let mut out = Vec::with_capacity(x.len());
    for (i, (&a, &b)) in x.iter().zip(y).enumerate() {
        if i % 4096 == 0 && is_cancelled(cancel) {
            return None;
        }
        out.push(a * b);
    }
    Some(out)
}

impl<'a> Guide<'a> {
    fn new(
        pixels: &'a [f32],
        w: usize,
        h: usize,
        radius: f32,
        eps: f32,
        cancel: Option<&'a AtomicBool>,
    ) -> Option<Self> {
        let mean = fractional_box(pixels, w, h, radius, cancel)?;
        let second = fractional_box(&product(pixels, pixels, cancel)?, w, h, radius, cancel)?;
        Some(Self {
            pixels,
            mean,
            second,
            w,
            h,
            radius,
            eps,
            cancel,
        })
    }

    fn filter(&self, src: &[f32]) -> Option<Vec<f32>> {
        let blur = |plane: &[f32]| fractional_box(plane, self.w, self.h, self.radius, self.cancel);
        // Reuse the source mean and cross moment as the intercept and
        // slope. Keep the original order of every floating-point operation.
        let mut b = blur(src)?;
        let mut a = blur(&product(self.pixels, src, self.cancel)?)?;
        for i in 0..a.len() {
            if i % 4096 == 0 && is_cancelled(self.cancel) {
                return None;
            }
            let var = (self.second[i] - self.mean[i] * self.mean[i]).max(0.);
            let cov = a[i] - self.mean[i] * b[i];
            a[i] = cov / (var + self.eps);
            b[i] -= a[i] * self.mean[i];
        }
        let mut out = blur(&a)?;
        drop(a);
        let mean_b = blur(&b)?;
        drop(b);
        for i in 0..out.len() {
            if i % 4096 == 0 && is_cancelled(self.cancel) {
                return None;
            }
            out[i] = out[i] * self.pixels[i] + mean_b[i];
        }
        (!is_cancelled(self.cancel)).then_some(out)
    }

    fn pair(&self, cr: &[f32], cb: &[f32]) -> Option<[Vec<f32>; 2]> {
        // Deliberately sequential to keep only one set of fit buffers live.
        Some([self.filter(cr)?, self.filter(cb)?])
    }
}

impl DenoisePlanes {
    /// Share the temporary guide mean with the spatial check. Neither it
    /// nor the second moment belongs in the retained Color target.
    pub(super) fn guided_color(
        &self,
        radius: f32,
        eps: f32,
        spread_gain: f32,
        rows: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<[Vec<f32>; 2]> {
        // Keep every preceding row: starting a running sum at a crop's
        // upper halo would change its rounding. Both guided-filter boxes
        // reach ceil(radius) rows below their output, as does spread's
        // lookup into the first mean. The raw edge tests still use the
        // complete guide. Borrow row prefixes without packing new planes.
        let halo = (radius.ceil() as usize).saturating_mul(2);
        let h = rows.saturating_add(halo).min(self.qh);
        let n = self.qw * h;
        let guide = Guide::new(&self.y[..n], self.qw, h, radius, eps, cancel)?;
        let mut pair = guide.pair(&self.raw_cr[..n], &self.raw_cb[..n])?;
        let [cr, cb] = &mut pair;
        cr.truncate(rows * self.qw);
        cb.truncate(rows * self.qw);
        self.limit_spread(cr, cb, &guide.mean, radius, spread_gain, cancel)?;
        Some(pair)
    }
}

pub(crate) fn guided_filter(
    guide: &[f32],
    src: &[f32],
    w: usize,
    h: usize,
    radius: usize,
    eps: f32,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    Guide::new(guide, w, h, radius as f32, eps, cancel)?.filter(src)
}

pub(super) fn guided_pair(
    guide: &[f32],
    [cr, cb]: [&[f32]; 2],
    w: usize,
    h: usize,
    radius: usize,
    eps: f32,
    cancel: Option<&AtomicBool>,
) -> Option<[Vec<f32>; 2]> {
    Guide::new(guide, w, h, radius as f32, eps, cancel)?.pair(cr, cb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    // The original one-channel formula, with independent means, moments
    // and coefficient buffers. Only the separable box blur is shared.
    fn reference(y: &[f32], p: &[f32], w: usize, h: usize, radius: usize, eps: f32) -> Vec<f32> {
        let blur = |x: &[f32]| super::super::box_blur(x, w, h, radius, None).unwrap();
        let mean_i = blur(y);
        let mean_p = blur(p);
        let ii: Vec<_> = y.iter().map(|v| v * v).collect();
        let corr_ii = blur(&ii);
        let ip: Vec<_> = y.iter().zip(p).map(|(v, x)| v * x).collect();
        let corr_ip = blur(&ip);
        let mut a = vec![0.; y.len()];
        let mut b = vec![0.; y.len()];
        for i in 0..y.len() {
            let var = (corr_ii[i] - mean_i[i] * mean_i[i]).max(0.);
            let cov = corr_ip[i] - mean_i[i] * mean_p[i];
            a[i] = cov / (var + eps);
            b[i] = mean_p[i] - a[i] * mean_i[i];
        }
        let mean_a = blur(&a);
        let mean_b = blur(&b);
        (0..y.len()).map(|i| mean_a[i] * y[i] + mean_b[i]).collect()
    }

    #[test]
    fn paired_and_single_filters_match_the_previous_formula_bit_for_bit() {
        for (w, h, r, eps) in [(1, 1, 3, 1e-8), (2, 17, 8, 0.002), (97, 53, 5, 0.0001)] {
            let plane = |seed: usize| {
                (0..w * h)
                    .map(|i| ((i * seed + 23) % 139) as f32 / 103. - 0.25)
                    .collect::<Vec<_>>()
            };
            let (y, cr, cb) = (plane(47), plane(13), plane(89));
            let pair = guided_pair(&y, [&cr, &cb], w, h, r, eps, None).unwrap();
            for (actual, p) in pair.iter().zip([&cr, &cb]) {
                let expected = reference(&y, p, w, h, r, eps);
                let single = guided_filter(&y, p, w, h, r, eps, None).unwrap();
                for result in [actual, &single] {
                    assert_eq!(result.len(), expected.len());
                    assert!(result
                        .iter()
                        .zip(&expected)
                        .all(|(a, b)| a.to_bits() == b.to_bits()));
                }
            }
        }
    }

    #[test]
    fn cancellation_is_checked_before_the_pair_and_again_between_channels() {
        let cancel = AtomicBool::new(false);
        let y = [0.1, 0.2, 0.4, 0.8];
        let cr = [-0.2, 0.3, 0.1, -0.1];
        let cb = [0.4, -0.2, 0.1, 0.];
        let stop = Some(&cancel);
        let guide = Guide::new(&y, 2, 2, 1., 0.01, stop).unwrap();
        let first = guide.filter(&cr).unwrap();
        cancel.store(true, Ordering::Relaxed);
        assert!(guide.filter(&cb).is_none());
        assert!(guided_pair(&y, [&cr, &cb], 2, 2, 1, 0.01, stop).is_none());
        assert!(guided_filter(&y, &cr, 2, 2, 1, 0.01, stop).is_none());
        cancel.store(false, Ordering::Relaxed);
        let pair = guided_pair(&y, [&cr, &cb], 2, 2, 1, 0.01, stop).unwrap();
        assert_eq!(pair, [first, guide.filter(&cb).unwrap()]);
    }
}
