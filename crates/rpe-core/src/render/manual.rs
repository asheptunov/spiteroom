//! Prepared manual noise reduction shared by display, export and range masks.
use super::*;
use luma_candidate::dct;

/// Normalized controls at the render boundary. Mask Noise has a single
/// independent strength, so its two retention controls stay neutral.
#[derive(Clone, Copy)]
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
        luma: Option<Vec<f32>>,
        wb: [f32; 2],
    },
    Preview(preview_nr::Filter),
    Blend(std::sync::Arc<Vec<[f32; 3]>>),
}

fn local_settings(settings: &DevelopSettings, amount: f32) -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        smooth_color_steps: settings.smooth_color_steps,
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
    if settings.process_version == ProcessVersion::V1 || settings.ai_denoise.requested() {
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
    } else {
        0
    }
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
        if settings.ai_denoise.requested() {
            return Some(None);
        }
        let Some(planes) = head.denoise.as_ref() else {
            if settings.process_version == ProcessVersion::V1 {
                return Some(None);
            }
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
                            !edge,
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
                    let mut y = vec![0.; head.cam.len()];
                    y.par_chunks_mut(head.width)
                        .zip(head.cam.par_chunks(head.width))
                        .try_for_each(|(line, pixels)| {
                            if is_cancelled(cancel) {
                                return None;
                            }
                            for (v, p) in line.iter_mut().zip(pixels) {
                                *v = (wb[0] * p[0] + 2. * p[1] + wb[1] * p[2]) * 0.25;
                            }
                            Some(())
                        })?;
                    Some(dct::correction(
                        &y,
                        head.width,
                        origin,
                        controls,
                        dct::Spectrum::new(head, raw, settings.process_version),
                        cancel,
                    )?)
                } else {
                    None
                };
                (pass, delta)
            }
        };
        Some(Some(Self::Native { pass, luma, wb }))
    }

    #[inline]
    pub(super) fn pixel(&self, head: &WorkingImage, x: usize, y: usize) -> [f32; 3] {
        let index = y * head.width + x;
        let (pass, luma, wb) = match self {
            Self::Blend(values) => return values[index],
            Self::Preview(filter) => return filter.pixel(index, head.cam[index]),
            Self::Native { pass, luma, wb } => (pass, luma, wb),
        };
        let p = pass.apply_relative(
            head.origin.0 as usize + x,
            head.origin.1 as usize + y,
            head.cam[index],
        );
        let Some(delta) = luma else {
            return p;
        };
        let d = delta[index];
        [
            (p[0] - d / wb[0]).max(0.),
            (p[1] - d).max(0.),
            (p[2] - d / wb[1]).max(0.),
        ]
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
                        None,
                    )
                    .unwrap()
                };
                assert!(actual == expected(correct));
                assert!(actual != expected(wrong));
            }
        }
    }
}

#[cfg(test)]
#[path = "manual_edge_tests.rs"]
mod edge_tests;
