//! Spatial support for native Color targets. The default planes, Luminance,
//! and integral radii continue to use the original integer box filter.
use super::{box_blur, is_cancelled, AtomicBool};
use rayon::prelude::*;

#[cfg(test)]
#[path = "radius_tests.rs"]
mod tests;

#[derive(Clone, Copy, Default)]
pub(crate) struct ColorFilter {
    pub smooth: bool,
    pub limit_spread: bool,
    /// Use `color_levels` instead of the guided filter.
    pub levels: bool,
}

pub(crate) fn effective_color_amount(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        25.0
    }
}

pub(crate) fn effective_luma_amount(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

impl ColorFilter {
    /// Start at the rounded Color 25 radius even with fractional calibration.
    /// Meet the ordinary scaled radius at the next integer. In particular,
    /// a base of 1.5 (narrow Smoothness) starts at 2 and stays there until
    /// the scaled radius exceeds 2.
    pub(super) fn reach(self, base: f32, scale: f32) -> f32 {
        let radius = (base * scale).max(1.);
        if !self.smooth {
            return radius.round();
        }
        let next = base.ceil().max(1.);
        if radius < next {
            let initial = base.round().max(1.);
            initial + (next - initial) * ((radius - base) / (next - base)).clamp(0., 1.)
        } else {
            radius
        }
    }

    /// The integer revision always used 3 as its spread threshold.
    /// Anchor the new gain at the actual default to avoid a jump just
    /// above 25 when a different calibration is in use.
    pub(super) fn spread_gain(self, base: f32, radius: f32) -> f32 {
        if !self.limit_spread {
            return 0.;
        }
        let start = if self.smooth {
            base.round().max(1.)
        } else {
            3.
        };
        crate::render::smoothstep(start, 2. * start, radius)
    }
}

/// Discrete spatial tests must move with the filtered target.
#[inline]
pub(super) fn interpolate(radius: f32, sample: impl Fn(usize) -> f32) -> f32 {
    let r = radius as usize;
    let a = sample(r);
    let f = radius.fract();
    if f == 0. {
        a
    } else {
        a + f * (sample(r + 1) - a)
    }
}

/// Slide the integer window and add the next two taps in proportion to
/// the fractional reach, separately on each axis. Weight only taps inside
/// the image, including for planes smaller than a single window.
pub(super) fn fractional_box(
    src: &[f32],
    w: usize,
    h: usize,
    radius: f32,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    if is_cancelled(cancel) {
        return None;
    }
    let r = (radius as usize).min(w.max(h));
    let f = radius.fract();
    if f == 0. {
        return box_blur(src, w, h, r, cancel);
    }
    let mut tmp = vec![0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return;
        }
        let input = &src[y * w..][..w];
        let mut sum = 0f32;
        let mut cnt = r.min(w);
        for &v in &input[..cnt] {
            sum += v;
        }
        let inv = 1. / ((2 * r + 1) as f32 + 2. * f);
        for (x, output) in row.iter_mut().enumerate() {
            if x + r < w {
                sum += input[x + r];
                cnt += 1;
            }
            if x > r && x + r + 1 < w {
                *output = (sum + f * (input[x - r - 1] + input[x + r + 1])) * inv;
            } else {
                let mut den = cnt as f32;
                let mut add = 0.;
                if x > r {
                    add += input[x - r - 1];
                    den += f;
                }
                if x + r + 1 < w {
                    add += input[x + r + 1];
                    den += f;
                }
                *output = (sum + f * add) / den;
            }
            if x >= r {
                sum -= input[x - r];
                cnt -= 1;
            }
        }
    });
    if is_cancelled(cancel) {
        return None;
    }
    let mut out = vec![0f32; w * h];
    let mut acc = vec![0f32; w];
    let row = |y: usize| &tmp[y * w..][..w];
    let mut cnt = r.min(h);
    for y in 0..cnt {
        for (a, v) in acc.iter_mut().zip(row(y)) {
            *a += v;
        }
    }
    for y in 0..h {
        if y % 16 == 0 && is_cancelled(cancel) {
            return None;
        }
        if y + r < h {
            for (a, v) in acc.iter_mut().zip(row(y + r)) {
                *a += v;
            }
            cnt += 1;
        }
        let up = y.checked_sub(r + 1).map(row);
        let down = (y + r + 1 < h).then(|| row(y + r + 1));
        let dst = &mut out[y * w..][..w];
        let inv = 1. / (cnt as f32 + f * (up.is_some() as u8 + down.is_some() as u8) as f32);
        match (up, down) {
            (Some(a), Some(b)) => {
                for x in 0..w {
                    dst[x] = (acc[x] + f * (a[x] + b[x])) * inv;
                }
            }
            (Some(a), None) | (None, Some(a)) => {
                for x in 0..w {
                    dst[x] = (acc[x] + f * a[x]) * inv;
                }
            }
            _ => {
                for x in 0..w {
                    dst[x] = acc[x] * inv;
                }
            }
        }
        if y >= r {
            for (a, v) in acc.iter_mut().zip(row(y - r)) {
                *a -= v;
            }
            cnt -= 1;
        }
    }
    (!is_cancelled(cancel)).then_some(out)
}
