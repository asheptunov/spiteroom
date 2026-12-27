//! Precision sharpening of V2.0 (#666). The strips and the first blur are shared.
use crate::render::{
    float_sharpen::{radius, Strip, MIN_SIGMA},
    gaussian_blur, gaussian_half_width, is_cancelled, smoothstep, DecodedRaw, DevelopSettings,
    LocalPass, SharpenPass, WorkingImage, LOCAL_SHARPEN_RADIUS,
};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Rows and columns that one pass reads on each side.
pub(in crate::render) fn reach(sigma: f32) -> usize {
    gaussian_half_width(sigma) + 2
}

pub(in crate::render) fn support(s: &DevelopSettings, downsample: usize) -> usize {
    let widest = |r: f32| reach((r / downsample.max(1) as f32).max(MIN_SIGMA));
    let global = if s.sharpen.amount > 0. {
        widest(radius(s.sharpen.radius))
    } else {
        0
    };
    let count = s
        .masks
        .iter()
        .filter(|m| m.opacity > 0. && m.adjustments.sharpness > 0.)
        .count();
    global + count * widest(LOCAL_SHARPEN_RADIUS)
}

/// Deterministic post-NR display-space noise sigma from capture ISO, NR sliders,
/// and preview downsample. Returns 0 at base ISO (<= 100 or uncalibrated) so
/// clean low-ISO and sub-code details stay completely unattenuated, while high-ISO
/// flat bokeh is smoothly damped via Wiener gain `E / (E + k*sigma^2)`.
pub(in crate::render) fn post_nr_noise_sigma(
    settings: &DevelopSettings,
    raw: &DecodedRaw,
    working: &WorkingImage,
) -> f32 {
    let iso = raw.metadata.iso.unwrap_or(100) as f32;
    let excess = (iso / 100. - 1.).max(0.).sqrt();
    if excess <= 0. {
        return 0.;
    }
    let luma_amt = (crate::denoise::effective_luma_amount(settings.luma_nr) / 100.).clamp(0., 1.);
    let mut nr_keep = 1.0 - 0.65 * super::dct::blend_weight(luma_amt);
    if settings.ai_denoise.enabled && settings.ai_denoise.amount > 0. {
        nr_keep *= 1.0 - 0.80 * (settings.ai_denoise.amount / 100.).clamp(0., 1.);
    }
    let ds = working.downsample.max(1) as f32;
    (0.0042 * excess * nr_keep.max(0.) / ds).min(0.065)
}

/// Separable 5x5 mean of squared high-pass energy `(luma - blurred)^2`.
fn pooled_hp_energy(luma: &[f32], blurred: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut horiz = vec![0.0f32; w * h];
    horiz.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let row = y * w;
        for (x, out) in dst.iter_mut().enumerate() {
            let mut sum = 0.0f32;
            for dx in -2isize..=2 {
                let xx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let hp = luma[row + xx] - blurred[row + xx];
                sum += hp * hp;
            }
            *out = sum * 0.2;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let ys = [-2isize, -1, 0, 1, 2]
            .map(|dy| (y as isize + dy).clamp(0, h as isize - 1) as usize * w);
        for (x, slot) in dst.iter_mut().enumerate() {
            *slot = (horiz[ys[0] + x]
                + horiz[ys[1] + x]
                + horiz[ys[2] + x]
                + horiz[ys[3] + x]
                + horiz[ys[4] + x])
                * 0.2;
        }
    });
    out
}

pub(in crate::render) fn apply(
    strip: &mut Strip,
    pass: &SharpenPass,
    noise_sigma: f32,
    local: Option<&LocalPass<'_>>,
    overlay: bool,
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let w = strip.width;
    let h = strip.pixels.len() / w;
    let luma: Vec<f32> = strip
        .pixels
        .par_iter()
        .map(|&[r, g, b]| 0.2126 * r + 0.7152 * g + 0.0722 * b)
        .collect();
    let blurred = gaussian_blur(&luma, w, h, pass.sigma, cancel)?;
    let weights = match pass.mask_threshold {
        Some(t) => Some(pass.mask_weights(&blurred, w, h, t, cancel)?),
        None => None,
    };
    let energy = (!overlay && noise_sigma > 0.).then(|| pooled_hp_energy(&luma, &blurred, w, h));
    let start = strip.start;
    strip
        .pixels
        .par_chunks_mut(w)
        .enumerate()
        .try_for_each(|(y, row)| {
            if is_cancelled(cancel) {
                return None;
            }
            for (x, rgb) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let mask = weights.as_ref().map_or(1., |m| m[i]);
                if overlay {
                    *rgb = [mask; 3];
                    continue;
                }
                let coverage = local.map_or(1., |p| p.coverage[start * w + i] * p.opacity);
                let hp = luma[i] - blurred[i];
                if mask <= 0. || coverage <= 0. || hp.abs() < 1e-6 {
                    continue;
                }
                let min = rgb.iter().copied().fold(1., f32::min);
                let max = rgb.iter().copied().fold(0., f32::max);
                // Noise-relative isotropic sharpening bounded by the 3x3
                // local extrema: preserves diagonal subpixel anti-aliasing
                // (no shock plateauing) and smooth bokeh grain (#666).
                let gain = pass.gain * mask * coverage;
                let ym = y.saturating_sub(1) * w;
                let y0 = y * w;
                let yp = (y + 1).min(h - 1) * w;
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w - 1);
                let (left, right, up, down) =
                    (luma[y0 + xm], luma[y0 + xp], luma[ym + x], luma[yp + x]);
                let (ul, ur, dl, dr) = (luma[ym + xm], luma[ym + xp], luma[yp + xm], luma[yp + xp]);
                let c = luma[i];
                // Isotropic 3x3 Laplacian: equal gain at (pi, 0) and (pi, pi)
                // so diagonal edges never get 2x zipper amplification.
                let lap =
                    c - (4. * c + 2. * (left + right + up + down) + ul + ur + dl + dr) * (1. / 16.);
                let n_min = left
                    .min(right)
                    .min(up.min(down))
                    .min(ul.min(ur).min(dl.min(dr)));
                let n_max = left
                    .max(right)
                    .max(up.max(down))
                    .max(ul.max(ur).max(dl.max(dr)));
                let p_h = (c - left.max(right)).max(0.);
                let p_v = (c - up.max(down)).max(0.);
                let p_d1 = (c - ul.max(dr)).max(0.);
                let p_d2 = (c - ur.max(dl)).max(0.);
                let ridge_peak =
                    p_h.max(p_v).max(p_d1).max(p_d2) - p_h.min(p_v).min(p_d1).min(p_d2);
                let v_h = (left.min(right) - c).max(0.);
                let v_v = (up.min(down) - c).max(0.);
                let v_d1 = (ul.min(dr) - c).max(0.);
                let v_d2 = (ur.min(dl) - c).max(0.);
                let ridge_valley =
                    v_h.max(v_v).max(v_d1).max(v_d2) - v_h.min(v_v).min(v_d1).min(v_d2);
                let ridge = ridge_peak.max(ridge_valley);
                let wiener = if noise_sigma > 0. {
                    let e = energy.as_ref().map_or(hp * hp, |buf| buf[i]);
                    let n2 = noise_sigma * noise_sigma;
                    e / (e + 4.5 * n2)
                } else {
                    1.0
                };
                let micro_w = smoothstep(0.008, 0.024, ridge) * wiener;
                let fine = (hp * (2.50 + 2.05 * pass.detail)
                    + lap * micro_w * (0.45 + 0.55 * pass.detail))
                    * wiener;
                let delta = gain * fine / (1. + fine.abs() / (pass.knee * 4.20));
                let margin = pass.knee * (0.08 + 0.25 * pass.detail) * gain.min(1.);
                let ext_scale = (0.45 + 0.65 * pass.detail) * gain.min(1.5);
                let hi_ext = ridge_peak * micro_w * ext_scale;
                let lo_ext = ridge_valley * micro_w * ext_scale;
                let lo = n_min.min(c) - c - margin - lo_ext;
                let hi = n_max.max(c) - c + margin + hi_ext;
                let d = delta.max(lo).min(hi).max(-min).min(1. - max);
                for c in rgb {
                    *c += d;
                }
            }
            Some(())
        })
}
