//! Color and Luminance noise reduction of V2.0 at full resolution.
use super::dct;
use crate::{
    calibration::Calibration,
    denoise::{self, v2_0::DenoiseApplyV2_0},
    render::{
        demosaic,
        luma_candidate::dct::Spectrum,
        manual::{luma_cache, Luminance},
        smooth_low_bit_edges, DecodedRaw, DevelopSettings, Frame, WorkingImage,
    },
};
use std::sync::{atomic::AtomicBool, Arc};

pub(in crate::render) struct Native<'a> {
    pass: DenoiseApplyV2_0<'a>,
    luma: Option<Arc<Vec<f32>>>,
    wb: [f32; 2],
}

impl<'a> Native<'a> {
    pub(in crate::render) fn prepare(
        head: &'a WorkingImage,
        planes: &'a denoise::DenoisePlanes,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        calib: &Calibration,
        local: Option<f32>,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let wb = planes.neutral_gains();
        // Masks may borrow a matching target but never replace the global one.
        let scope = planes.scope(local.is_none(), head.origin.1 as usize + head.height);
        let iso = raw.metadata.iso;
        let mut pass =
            DenoiseApplyV2_0::prepare(planes, settings, local, iso, calib, scope, cancel)?;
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
        let luma = if controls.amount > 0. {
            // Measure Y before Color. Clipping a negative sample now would add
            // the removed noise back when its DCT delta is negative. Floor both
            // corrections together in pixel().
            if settings.signed_luminance {
                pass.blend_signed_color(dct::blend_weight(controls.amount));
            }
            let spectrum = Spectrum::new(head, raw, settings.process_version);
            let key = luma_cache::Key::new(wb, controls, spectrum, settings.v2_minor);
            let noise = planes.noise_v2_0();
            Some(luma_cache::cached(
                head,
                key,
                local.is_none(),
                cancel,
                |y, origin| {
                    let noise = Some(noise);
                    dct::correction(y, head.width, origin, controls, spectrum, noise, cancel)
                },
            )?)
        } else {
            None
        };
        Some(Self { pass, luma, wb })
    }

    #[inline]
    pub(in crate::render) fn pixel(&self, head: &WorkingImage, x: usize, y: usize) -> [f32; 3] {
        let index = y * head.width + x;
        let p = self.pass.apply_relative(
            head.origin.0 as usize + x,
            head.origin.1 as usize + y,
            head.cam[index],
        );
        let Some(delta) = &self.luma else {
            return p;
        };
        let (d, wb) = (delta[index], self.wb);
        [
            (p[0] - d / wb[0]).max(0.),
            (p[1] - d).max(0.),
            (p[2] - d / wb[1]).max(0.),
        ]
    }
}
