//! Prepared manual noise reduction shared by display, export and range masks.
use super::*;
use crate::develop::uses_v2_0;
use luma_candidate::dct;
use std::sync::Arc;

pub(super) mod luma_cache;

/// Normalized controls at the render boundary. Mask Noise has a single
/// independent strength, so its two retention controls stay neutral.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Luminance {
    pub amount: f32,
    pub detail: f32,
    pub contrast: f32,
    pub smooth_mottling: bool,
    pub smooth_bayer_shadows: bool,
}

impl Luminance {
    pub(super) fn new(settings: &DevelopSettings, local: Option<f32>) -> Self {
        let tune = local.is_none() && settings.process_version == ProcessVersion::V2;
        let detail = if tune && settings.luma_detail.is_finite() {
            (settings.luma_detail.clamp(0., 100.) - 50.) / 50.
        } else {
            0.
        };
        let contrast = if tune {
            denoise::effective_luma_amount(settings.luma_contrast) * 0.01
        } else {
            0.
        };
        Self {
            amount: denoise::effective_luma_amount(local.unwrap_or(settings.luma_nr)) * 0.01,
            detail,
            contrast,
            smooth_mottling: settings.smooth_mottling,
            smooth_bayer_shadows: settings.smooth_bayer_shadows,
        }
    }
}

pub(super) enum ManualNr<'a> {
    Native {
        pass: denoise::DenoiseApply<'a>,
        luma: Option<Arc<Vec<f32>>>,
        wb: [f32; 2],
        preserve_hue_clamp: bool,
    },
    V2_0(v2_0::manual::Native<'a>),
    Preview(preview_nr::Filter),
    Blend(std::sync::Arc<Vec<[f32; 3]>>),
}

// V2.0 masks left out balance_xtrans_guide, limit_color_spread,
// smooth_edge_support and smooth_halo_guard. A V2.0 preview reads none of them.
fn local_settings(settings: &DevelopSettings, amount: f32) -> DevelopSettings {
    DevelopSettings {
        v2_minor: settings.v2_minor,
        process_version: ProcessVersion::V2,
        smooth_color_steps: settings.smooth_color_steps,
        balance_xtrans_guide: settings.balance_xtrans_guide,
        limit_color_spread: settings.limit_color_spread,
        smooth_edge_support: settings.smooth_edge_support,
        smooth_halo_guard: settings.smooth_halo_guard,
        match_xtrans_preview: settings.match_xtrans_preview,
        color_nr: amount,
        luma_nr: amount,
        ..Default::default()
    }
}

// The filter and the preview footprint must agree even for a tiny blend.
// Legacy edits use their original amount and opacity independently.
pub(super) fn local_noise(settings: &DevelopSettings, mask: &Mask) -> (f32, f32, bool) {
    let a = &mask.adjustments;
    let opacity = mask.opacity.clamp(0., 1.);
    if a.blend_noise
        && a.noise > 0.
        && settings.process_version == ProcessVersion::V2
        && settings.noise_before_local
    {
        (100., opacity * (a.noise.min(100.) / 100.), true)
    } else {
        (a.noise, opacity, false)
    }
}

pub(super) fn support(raw: &DecodedRaw, settings: &DevelopSettings, ds: usize) -> usize {
    if settings.process_version == ProcessVersion::V1
        || (settings.ai_denoise.requested() && !ai::has_manual(settings))
    {
        return 0;
    }
    let local = settings
        .masks
        .iter()
        .filter(|m| m.opacity > 0.)
        .map(|m| local_noise(settings, m).0)
        .fold(0.0_f32, f32::max);
    if ds > 1 {
        let global = preview_nr::support(settings, ds);
        return if local > 0. {
            global.max(preview_nr::support(&local_settings(settings, local), ds))
        } else {
            global
        };
    }
    if denoise::effective_luma_amount(settings.luma_nr) > 0. || local > 0. {
        // Reserve the entire filter footprint while Luminance is active.
        // Native windows keep their geometry both across the 60% knee
        // and when switching the same X-Trans edit between reconstructions.
        if raw.metadata.cfa_dims() == (6, 6) && demosaic::supported(&raw.metadata) {
            if settings.smooth_mottling {
                dct::PLANE_SUPPORT
            } else {
                dct::WIDE_SUPPORT
            }
        } else if raw.metadata.cfa_dims() == (2, 2)
            && demosaic::supported(&raw.metadata)
            && settings.smooth_bayer_shadows
        {
            dct::WIDE_SUPPORT
        } else {
            dct::SUPPORT
        }
    } else if settings.color_nr > 0.
        && settings.smooth_halo_guard
        && settings.smooth_edge_support
        && !uses_v2_0(settings)
    {
        // Reserve a border for the 3x3 binomial luminance guide (#683) and the
        // pixels around thin lines (#715), so 1:1 cropped renders match
        // whole-frame exports bit-for-bit at Luma 0.
        denoise::REACH
    } else {
        0
    }
}

#[inline]
fn binomial3_luma(head: &WorkingImage, wb: [f32; 2], x: usize, y: usize, sigma_y: f32) -> f32 {
    let (w, h) = (head.width, head.height);
    let y_at = |px: usize, py: usize| -> f32 {
        let c = head.cam[py * w + px];
        (c[0] * wb[0] + 2.0 * c[1] + c[2] * wb[1]) * 0.25
    };
    let l0 = y_at(x, y);
    let xm = x.saturating_sub(1);
    let xp = (x + 1).min(w - 1);
    let ym = y.saturating_sub(1);
    let yp = (y + 1).min(h - 1);
    let avg = (4.0 * l0
        + 2.0 * (y_at(xm, y) + y_at(xp, y) + y_at(x, ym) + y_at(x, yp))
        + y_at(xm, ym)
        + y_at(xp, ym)
        + y_at(xm, yp)
        + y_at(xp, yp))
        * (1.0 / 16.0);
    let lim = 2.0 * sigma_y;
    avg.clamp(l0 - lim, l0 + lim)
}

impl<'a> ManualNr<'a> {
    /// An absent outer value means cancellation. The inner one means bypass.
    pub(super) fn prepare(
        head: &'a WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        calib: &Calibration,
        local: Option<f32>,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Self>> {
        if is_cancelled(cancel) {
            return None;
        }
        if settings.ai_denoise.requested()
            && (local.is_some() || !ai::has_manual(settings) || head.ai_plate.is_some())
        {
            return Some(None);
        }
        let Some(planes) = head.denoise.as_ref() else {
            if settings.process_version == ProcessVersion::V1 {
                return Some(None);
            }
            // A bounded Fit AI head has already blended the plate into its
            // camera pixels. Filter those pixels with the ordinary proxy NR.
            let ai_proxy =
                (head.ai_wb.is_some() && ai::has_manual(settings)).then(|| DevelopSettings {
                    ai_denoise: Default::default(),
                    masks: Vec::new(),
                    ..*settings
                });
            let settings = ai_proxy.as_ref().unwrap_or(settings);
            let mask = local.map(|amount| local_settings(settings, amount));
            return Some(
                preview_nr::Filter::prepare(
                    head,
                    raw,
                    mask.as_ref().unwrap_or(settings),
                    local.is_none(),
                    cancel,
                )?
                .map(Self::Preview),
            );
        };
        if uses_v2_0(settings) {
            let native = v2_0::manual::Native::prepare;
            return Some(Some(Self::V2_0(native(
                head, planes, raw, settings, calib, local, cancel,
            )?)));
        }
        let color = local.unwrap_or(settings.color_nr);
        let luma = local.unwrap_or(settings.luma_nr);
        let wb = planes.neutral_gains();
        // Masks may borrow a matching target but never replace the global one.
        let prepare = |luma, filter| {
            denoise::DenoiseApply::prepare_scoped(
                planes,
                color,
                luma,
                calib,
                planes.scope(local.is_none(), head.origin.1 as usize + head.height),
                filter,
                cancel,
            )
        };
        let (pass, luma) = match settings.process_version {
            ProcessVersion::V1 => (prepare(luma, Default::default())?, None),
            ProcessVersion::V2 => {
                let tuning = denoise::ChromaTuning::new(settings, local);
                let mut pass = prepare(0., tuning.filter)?.tune_color(
                    raw.metadata.iso,
                    tuning,
                    calib,
                    cancel,
                )?;
                if smooth_low_bit_edges(settings, raw) {
                    let step = Frame::new(raw).inv_range.into_iter().fold(0., f32::max);
                    pass.scale_edge_guard(step * wb[0].max(wb[1]).max(1.));
                }
                let origin = (head.origin.0 as usize, head.origin.1 as usize);
                if local.is_none() {
                    pass.prepare_light_ranges(origin, head.width, head.height, cancel)?;
                }
                if settings.align_xtrans_color
                    && raw.metadata.cfa_dims() == (6, 6)
                    && demosaic::supported(&raw.metadata)
                {
                    let (box_head, signed_dims) = match head.demosaic {
                        demosaic::Head::Cached { edge, sampling, .. } => (
                            edge.is_none(),
                            (sampling != demosaic::GuideSampling::Legacy).then_some(head.full_dims),
                        ),
                        demosaic::Head::Probe => (false, None),
                    };
                    pass.align_xtrans(box_head, signed_dims);
                }
                let controls = Luminance::new(settings, local);
                let delta = if controls.amount > 0. {
                    // Measure Y before Color. Clipping a negative sample now
                    // would add the removed noise back when its DCT delta
                    // is negative. Floor both corrections together in pixel().
                    if settings.signed_luminance {
                        pass.blend_signed_color(dct::blend_weight(controls.amount));
                    }
                    let spectrum = dct::Spectrum::new(head, raw, settings.process_version);
                    let key = luma_cache::Key::new(wb, controls, spectrum, settings.v2_minor);
                    let noise = Some(planes.noise_model());
                    let global = local.is_none();
                    Some(luma_cache::cached(head, key, global, cancel, |y, at| {
                        dct::correction(y, head.width, at, controls, spectrum, noise, cancel)
                    })?)
                } else {
                    None
                };
                (pass, delta)
            }
        };
        let preserve_hue_clamp = settings.process_version == ProcessVersion::V2
            && settings.smooth_halo_guard
            && settings.smooth_edge_support;
        Some(Some(Self::Native {
            pass,
            luma,
            wb,
            preserve_hue_clamp,
        }))
    }

    #[inline]
    pub(super) fn pixel(&self, head: &WorkingImage, x: usize, y: usize) -> [f32; 3] {
        let index = y * head.width + x;
        let (pass, luma, wb, preserve_hue_clamp) = match self {
            Self::Blend(values) => return values[index],
            Self::Preview(filter) => return filter.pixel(index, head.cam[index]),
            Self::V2_0(native) => return native.pixel(head, x, y),
            Self::Native {
                pass,
                luma,
                wb,
                preserve_hue_clamp,
            } => (pass, luma, wb, *preserve_hue_clamp),
        };
        let p = if preserve_hue_clamp {
            let sig = head.denoise.as_ref().map_or(0.0, |pl| {
                let c = head.cam[index];
                let l = (c[0] * wb[0] + 2.0 * c[1] + c[2] * wb[1]) * 0.25;
                pl.noise_model().sigma(l)
            });
            let y_g = binomial3_luma(head, *wb, x, y, sig);
            pass.apply_relative_guided(
                head.origin.0 as usize + x,
                head.origin.1 as usize + y,
                head.cam[index],
                y_g,
                denoise::Surroundings {
                    cam: &head.cam,
                    width: head.width,
                    at: (x, y),
                },
            )
        } else {
            pass.apply_relative(
                head.origin.0 as usize + x,
                head.origin.1 as usize + y,
                head.cam[index],
            )
        };
        let Some(delta) = luma else {
            return p;
        };
        let d = delta[index];
        let rgb = [p[0] - d / wb[0], p[1] - d, p[2] - d / wb[1]];
        if preserve_hue_clamp {
            let sig = head.denoise.as_ref().map_or(0.0, |pl| {
                let l = (rgb[0] * wb[0] + 2.0 * rgb[1] + rgb[2] * wb[1]) * 0.25;
                pl.noise_model().sigma(l)
            });
            let y_g = binomial3_luma(head, *wb, x, y, sig) - d;
            denoise::project_nonneg_guided(rgb, *wb, y_g)
        } else {
            rgb.map(|v| v.max(0.))
        }
    }
}

/// Each covered Noise adjustment replaces only the denoised sensor
/// sample. At full coverage the last sample wins exactly. Earlier mask
/// colors remain available for the subsequent local adjustment pass.
#[inline]
pub(super) fn blend_local(
    head: &WorkingImage,
    x: usize,
    y: usize,
    mut camera: [f32; 3],
    locals: &[LocalPass<'_>],
) -> [f32; 3] {
    let i = y * head.width + x;
    for pass in locals {
        if let Some(noise) = &pass.noise {
            let t = pass.coverage[i] * pass.noise_opacity;
            if t > 0. {
                let sample = noise.pixel(head, x, y);
                camera = if t >= 1. {
                    sample
                } else {
                    std::array::from_fn(|j| camera[j] + (sample[j] - camera[j]) * t)
                };
            }
        }
    }
    camera
}

#[cfg(test)]
mod tests {
    use super::super::tests::{synth_raw, XTRANS};
    use super::*;

    #[test]
    fn x_trans_luma_spectrum_tracks_the_head_for_global_and_mask_noise() {
        let mut raw = synth_raw(72, 60, 4095, [1.; 4], None, |x, y| {
            (1300 + (x * 57 + y * 91 + x * y * 17) % 380) as u16
        });
        raw.metadata.cfa_pattern = XTRANS.into();
        raw.metadata.black_levels = vec![0.; 36];
        let cpu = CpuRenderer::default();
        let params = RenderParams::full();
        let standard = DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: crate::V2Minor::LATEST,
            luma_nr: 80.,
            ..Default::default()
        };
        let edge = DevelopSettings {
            edge_demosaic: true,
            ..standard.clone()
        };
        let build = |s| {
            cpu.working_image_for_settings(&raw, &params, s, None)
                .unwrap()
        };
        let probe = demosaic::working_image(&cpu, &raw, &params, None)
            .unwrap()
            .unwrap();
        use dct::Spectrum::{EdgeXTrans, SixPixelBox, White};
        assert!(dct::Spectrum::new(&probe, &raw, ProcessVersion::V1) == White);
        for (head, edit, correct, wrong) in [
            (build(&standard), &standard, SixPixelBox, EdgeXTrans),
            (build(&edge), &edge, EdgeXTrans, SixPixelBox),
            // Diagnostic heads keep their own reconstruction even with standard edits.
            (probe, &standard, EdgeXTrans, SixPixelBox),
        ] {
            let y: Vec<_> = head
                .cam
                .iter()
                .map(|p| (p[0] + 2. * p[1] + p[2]) * 0.25)
                .collect();
            for local in [None, Some(65.)] {
                let pass = ManualNr::prepare(&head, &raw, edit, &cpu.calibration, local, None)
                    .unwrap()
                    .unwrap();
                let ManualNr::Native {
                    luma: Some(actual), ..
                } = pass
                else {
                    panic!("missing native luma pass");
                };
                let expected = |model| {
                    dct::correction(
                        &y,
                        head.width,
                        (0, 0),
                        Luminance::new(edit, local),
                        model,
                        head.denoise.as_ref().map(|p| p.noise_model()),
                        None,
                    )
                    .unwrap()
                };
                assert!(*actual == expected(correct));
                assert!(*actual != expected(wrong));
            }
        }
    }

    #[test]
    fn color_only_v2_crop_matches_full_frame_with_binomial_guide() {
        let raw = synth_raw(72, 60, 4095, [1.8, 1.0, 1.5, 1.0], None, |x, y| {
            let v = match (2 * x + y) % 41 {
                0..=5 => 3700, // thin lines, which look at the pixels around them
                _ if x + y >= 66 => 2800,
                _ => 700,
            };
            (v + ((x * 37 + y * 53) % 190)) as u16
        });
        let cpu = CpuRenderer::default();
        let mut settings = DevelopSettings {
            color_nr: 60.,
            luma_nr: 0.,
            ..Default::default()
        };
        settings.upgrade_process();
        assert!(support(&raw, &settings, 1) >= denoise::REACH);
        let full = cpu.render(&raw, &settings, &RenderParams::full()).unwrap();
        let rect = (13usize, 17usize, 31usize, 29usize);
        let crop = cpu
            .render(
                &raw,
                &settings,
                &RenderParams {
                    downsample: 1,
                    region: Some(rect),
                },
            )
            .unwrap();
        for y in 0..rect.3 {
            for x in 0..rect.2 {
                let fi = ((rect.1 + y) * full.image.width + (rect.0 + x)) * 4;
                let ci = (y * crop.image.width + x) * 4;
                assert_eq!(
                    &full.image.rgba[fi..fi + 4],
                    &crop.image.rgba[ci..ci + 4],
                    "Luma=0 Color=60 crop mismatch at ({x},{y})"
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "manual_edge_tests.rs"]
mod edge_tests;
