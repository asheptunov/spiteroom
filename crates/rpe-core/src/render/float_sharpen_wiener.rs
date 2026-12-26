//! Post-NR display-space noise LUT, kernel high-pass share, and subtractive
//! Wiener sharpening gain for V2 Precision sharpening (#666, #676).
use super::{
    gaussian_half_width, luma_candidate::dct, smoothstep, DecodedRaw, DevelopSettings, WorkingImage,
};
use crate::denoise::NoiseModel;
use rayon::prelude::*;

const LUT_LEN: usize = 65;

/// Flat-patch floor at Luminance NR = 0 (preserves high-ISO fine texture such
/// as fur and fabric weave when the user has not requested luma smoothing).
pub(super) const FLOOR_L0: f32 = 0.72;
/// Flat-patch floor at Luminance NR >= 35 (keeps denoised high-ISO bokeh clean
/// while real edges ramp smoothly to unity via subtractive Wiener gain).
pub(super) const FLOOR_L35: f32 = 0.20;

/// Display-space post-NR noise model and flat-patch Wiener floor shared across
/// all strips of a render (crop-invariant by construction).
#[derive(Clone, Copy)]
pub(super) struct WienerModel {
    sigma_lut: [f32; LUT_LEN],
    floor: f32,
}

impl WienerModel {
    /// Constant display-space noise sigma across all luminances (for unit tests).
    #[cfg(test)]
    pub(super) fn constant(sigma_d: f32, floor: f32) -> Self {
        Self {
            sigma_lut: [sigma_d.max(0.0); LUT_LEN],
            floor: floor.clamp(0.0, 1.0),
        }
    }

    /// Build from the full-frame `NoiseModel` and global neutral-grey display
    /// transfer `neutral_luma(y_lin) -> L_display in [0, 1]`.
    pub(super) fn build(
        settings: &DevelopSettings,
        raw: &DecodedRaw,
        working: &WorkingImage,
        neutral_luma: impl Fn(f32) -> f32,
    ) -> Self {
        let luma_amt =
            (crate::denoise::effective_luma_amount(settings.luma_nr) / 100.0).clamp(0.0, 1.0);
        // Fitted against post-#684 smooth rational DCT residual noise on flat
        // high-ISO patches: L0=1.00, L35≈0.50, L60≈0.36, L100≈0.15.
        let mut nr_keep = (1.0 - 0.85 * dct::blend_weight(luma_amt)).max(0.05);
        if settings.ai_denoise.enabled && settings.ai_denoise.amount > 0.0 {
            nr_keep *= 1.0 - 0.80 * (settings.ai_denoise.amount / 100.0).clamp(0.0, 1.0);
        }
        let ds = working.downsample.max(1) as f32;
        let scale = nr_keep / ds;
        let floor = FLOOR_L0 + (FLOOR_L35 - FLOOR_L0) * smoothstep(0.0, 0.35, luma_amt);

        // When no full-res calibrated model exists (e.g. downsampled previews
        // or synthetic tests), fall back to the ISO prior (defaulting to base
        // ISO 100 when metadata omits ISO so clean synthetic inputs keep g = 1).
        let noise = working.denoise.as_ref().map_or_else(
            || NoiseModel::from_iso(Some(raw.metadata.iso.unwrap_or(100))),
            |p| p.noise_model(),
        );

        // Sample 129 log-spaced linear luminances through the global display
        // pipeline and compute local dL/dy * sigma_lin(y) * nr_keep / ds.
        const SAMPLES: usize = 129;
        let y_min = 1e-4_f32;
        let y_max = 4.0_f32;
        let ratio = (y_max / y_min).ln() / (SAMPLES - 2) as f32;
        let mut ys = [0.0f32; SAMPLES];
        let mut ls = [0.0f32; SAMPLES];
        for k in 0..SAMPLES {
            let y = if k == 0 {
                0.0
            } else {
                y_min * (ratio * (k - 1) as f32).exp()
            };
            ys[k] = y;
            ls[k] = neutral_luma(y).clamp(0.0, 1.0);
        }

        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(SAMPLES);
        for k in 0..SAMPLES - 1 {
            let dl = ls[k + 1] - ls[k];
            let dy = ys[k + 1] - ys[k];
            if dl > 1e-6 && dy > 0.0 {
                let l_mid = 0.5 * (ls[k] + ls[k + 1]);
                let y_mid = 0.5 * (ys[k] + ys[k + 1]);
                let sig = (noise.sigma(y_mid) * (dl / dy) * scale).min(0.15);
                pts.push((l_mid, sig));
            }
        }

        let mut sigma_lut = [0.0f32; LUT_LEN];
        if !pts.is_empty() {
            let mut j = 0usize;
            for (i, slot) in sigma_lut.iter_mut().enumerate() {
                let l = i as f32 / (LUT_LEN - 1) as f32;
                while j + 1 < pts.len() && pts[j + 1].0 < l {
                    j += 1;
                }
                *slot = if l <= pts[0].0 {
                    pts[0].1
                } else if j + 1 >= pts.len() {
                    pts[pts.len() - 1].1
                } else {
                    let (l0, s0) = pts[j];
                    let (l1, s1) = pts[j + 1];
                    let t = ((l - l0) / (l1 - l0).max(1e-7)).clamp(0.0, 1.0);
                    s0 + t * (s1 - s0)
                };
            }
        }
        Self { sigma_lut, floor }
    }

    #[inline]
    pub(super) fn sigma_at(&self, luma: f32) -> f32 {
        let pos = luma.clamp(0.0, 1.0) * (LUT_LEN - 1) as f32;
        let i = (pos as usize).min(LUT_LEN - 2);
        let f = pos - i as f32;
        self.sigma_lut[i] + f * (self.sigma_lut[i + 1] - self.sigma_lut[i])
    }

    #[inline]
    pub(super) fn has_noise(&self) -> bool {
        self.sigma_lut.iter().any(|&s| s > 0.004)
    }

    /// Subtractive Wiener gain `g in [floor, 1]` with low-ISO unity protection:
    /// - `v = smoothstep(0.004, 0.012, sigma_d)` keeps low-ISO detail at `g = 1`.
    /// - `w = clamp((E - 1.5 * n2) / max(E, 1e-12), 0, 1)` gives true unbiased
    ///   signal-to-noise weighting instead of `E / (E + 4.5 * n2)`.
    #[inline]
    pub(super) fn gain(&self, energy: f32, sigma_d: f32, hp_share: f32) -> f32 {
        let v = smoothstep(0.004, 0.012, sigma_d);
        if v <= 0.0 {
            return 1.0;
        }
        let n = hp_share * sigma_d;
        let n2 = n * n;
        let w = ((energy - 1.5 * n2) / energy.max(1e-12)).clamp(0.0, 1.0);
        1.0 - v * (1.0 - self.floor) * (1.0 - w)
    }
}

/// High-pass white-noise gain `sqrt(Var(I - G_sigma * I))` for the exact
/// discrete separable Gaussian kernel used by `gaussian_blur`. Equals ~0.870
/// at `sigma = 1.0` and scales smoothly for arbitrary radius `0.5..3.0` (#676).
pub(super) fn hp_share(sigma: f32) -> f32 {
    let half = gaussian_half_width(sigma) as i64;
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    let mut k = Vec::with_capacity((2 * half + 1) as usize);
    let mut sum = 0.0f32;
    for i in -half..=half {
        let v = (-((i * i) as f32) * inv_2s2).exp();
        k.push(v);
        sum += v;
    }
    let k0 = k[half as usize] / sum;
    let sum_k2: f32 = k.iter().map(|&v| (v / sum).powi(2)).sum();
    (1.0 - 2.0 * k0 * k0 + sum_k2 * sum_k2).max(0.0).sqrt()
}

/// Separable 5x5 mean of squared high-pass energy `(luma - blurred)^2`.
pub(super) fn pooled_hp_energy(luma: &[f32], blurred: &[f32], w: usize, h: usize) -> Vec<f32> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::srgb_gamma;
    use crate::render::{tests::synth_raw, CpuRenderer, RenderParams, Renderer};

    #[test]
    fn hp_share_matches_analytical_white_noise_highpass_gain() {
        let s1 = hp_share(1.0);
        assert!((s1 - 0.870).abs() < 0.01, "sigma=1.0 hp_share={s1}");
        assert!(hp_share(0.5) < s1 && hp_share(2.0) > s1 && hp_share(3.0) < 1.0);
    }

    #[test]
    fn wiener_model_gives_unity_at_iso125_and_distinct_l0_l35_flat_floors() {
        let mut raw = synth_raw(12, 12, 4095, [1.; 4], None, |_, _| 500);
        let cpu = CpuRenderer::default();
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();

        // ISO 125 midtones: sigma_d < 0.004 => unity gain even on flat patches.
        raw.metadata.iso = Some(125);
        let head125 = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let m125 = WienerModel::build(&settings, &raw, &head125, |y| srgb_gamma(y.clamp(0.0, 1.0)));
        let sig125 = m125.sigma_at(0.45);
        assert!(sig125 < 0.004, "ISO 125 midtone sigma_d={sig125}");
        assert_eq!(m125.gain(0.0, sig125, 0.87), 1.0);

        // ISO 12800: L0 keeps high flat floor (~FLOOR_L0) while L35 damps bokeh (~FLOOR_L35).
        raw.metadata.iso = Some(12800);
        let head_hi = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let m_l0 = WienerModel::build(&settings, &raw, &head_hi, |y| srgb_gamma(y.clamp(0.0, 1.0)));
        let sig_l0 = m_l0.sigma_at(0.45);
        assert!(sig_l0 > 0.015, "ISO 12800 L0 sigma_d={sig_l0}");
        let g_l0_flat = m_l0.gain(0.87 * 0.87 * sig_l0 * sig_l0, sig_l0, 0.87);
        assert!(
            (g_l0_flat - FLOOR_L0).abs() < 0.02,
            "L0 flat gain={g_l0_flat} expected ~{FLOOR_L0}"
        );

        let mut s_l35 = settings.clone();
        s_l35.luma_nr = 35.0;
        let m_l35 = WienerModel::build(&s_l35, &raw, &head_hi, |y| srgb_gamma(y.clamp(0.0, 1.0)));
        let sig_l35 = m_l35.sigma_at(0.45);
        assert!(sig_l35 < sig_l0 * 0.60, "L35 nr_keep should reduce sigma_d");
        let g_l35_flat = m_l35.gain(0.87 * 0.87 * sig_l35 * sig_l35, sig_l35, 0.87);
        assert!(
            (g_l35_flat - FLOOR_L35).abs() < 0.05,
            "L35 flat gain={g_l35_flat} expected ~{FLOOR_L35}"
        );
        // Strong real edge (E = 100 * n2) ramps cleanly near 1.0 even at L35.
        let n2 = (0.87 * sig_l35).powi(2);
        assert!(m_l35.gain(100.0 * n2, sig_l35, 0.87) > 0.98);
    }

    #[test]
    fn non_multiple_of_four_crop_matches_full_export_with_wiener_sharpen() {
        let (w, h) = (96usize, 80usize);
        let mut raw = synth_raw(w, h, 4095, [1.8, 1.0, 1.5, 1.0], None, |x, y| {
            let edge = if x > 44 { 1800 } else { 520 };
            (edge + ((x * 29 + y * 43) % 90)) as u16
        });
        raw.metadata.black_levels = vec![200.0; 4];
        raw.metadata.iso = Some(6400);
        let mut s = DevelopSettings::default();
        assert!(s.upgrade_process());
        s.float_sharpen = true;
        s.luma_nr = 35.0;
        s.color_nr = 25.0;

        let cpu = CpuRenderer::default();
        let full = cpu.render(&raw, &s, &RenderParams::full()).unwrap();
        let (rx, ry, rw, rh) = (13usize, 19usize, 45usize, 37usize);
        let crop = cpu
            .render(
                &raw,
                &s,
                &RenderParams {
                    downsample: 1,
                    region: Some((rx, ry, rw, rh)),
                },
            )
            .unwrap();
        for y in 0..rh {
            for x in 0..rw {
                let fi = ((ry + y) * w + (rx + x)) * 4;
                let ci = (y * rw + x) * 4;
                assert_eq!(
                    &crop.image.rgba[ci..ci + 4],
                    &full.image.rgba[fi..fi + 4],
                    "crop/full mismatch at ({x},{y})"
                );
            }
        }
    }
}
