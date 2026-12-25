//! Post-NR noise floor model and 5x5 pooled high-pass energy for noise-relative
//! V2 Precision sharpening (#666).
use super::{luma_candidate::dct, DecodedRaw, DevelopSettings, WorkingImage};
use rayon::prelude::*;

/// Deterministic post-NR display-space noise sigma from capture ISO, NR sliders,
/// and preview downsample. Returns 0 at base ISO (<= 100 or uncalibrated) so
/// clean low-ISO and sub-code details stay completely unattenuated, while high-ISO
/// flat bokeh is smoothly damped via Wiener gain `E / (E + k*sigma^2)`.
pub(super) fn post_nr_noise_sigma(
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
    let mut nr_keep = 1.0 - 0.65 * dct::blend_weight(luma_amt);
    if settings.ai_denoise.enabled && settings.ai_denoise.amount > 0. {
        nr_keep *= 1.0 - 0.80 * (settings.ai_denoise.amount / 100.).clamp(0., 1.);
    }
    let ds = working.downsample.max(1) as f32;
    (0.0042 * excess * nr_keep.max(0.) / ds).min(0.065)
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
    use crate::render::{tests::synth_raw, CpuRenderer, RenderParams};

    #[test]
    fn post_nr_noise_sigma_is_zero_at_base_iso_and_scales_with_iso_nr_and_zoom() {
        let mut raw = synth_raw(16, 16, 4095, [1.; 4], None, |_, _| 500);
        let cpu = CpuRenderer::default();
        let head = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let base = DevelopSettings::default();
        assert_eq!(post_nr_noise_sigma(&base, &raw, &head), 0.0);

        raw.metadata.iso = Some(6400);
        let hi_no_nr = post_nr_noise_sigma(&base, &raw, &head);
        assert!(hi_no_nr > 0.02, "expected high-ISO sigma, got {hi_no_nr}");

        let mut with_luma_nr = base.clone();
        with_luma_nr.luma_nr = 35.0;
        let hi_luma = post_nr_noise_sigma(&with_luma_nr, &raw, &head);
        assert!(hi_luma < hi_no_nr * 0.75 && hi_luma > 0.01);

        let mut with_ai = with_luma_nr.clone();
        with_ai.ai_denoise.enabled = true;
        with_ai.ai_denoise.amount = 60.0;
        assert!(post_nr_noise_sigma(&with_ai, &raw, &head) < hi_luma * 0.6);

        let half = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample: 2,
                    region: None,
                },
                None,
            )
            .unwrap();
        assert!(post_nr_noise_sigma(&base, &raw, &half) < hi_no_nr * 0.6);
    }
}
