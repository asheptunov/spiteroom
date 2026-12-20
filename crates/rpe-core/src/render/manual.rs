//! Prepared manual noise reduction shared by display, export and range masks.
use super::*;
use luma_candidate::dct;

pub(super) struct ManualNr<'a> {
    pass: denoise::DenoiseApply<'a>,
    luma: Option<Vec<f32>>,
    wb: [f32; 2],
}

pub(super) fn support(settings: &DevelopSettings, ds: usize) -> usize {
    if settings.process_version == ProcessVersion::V1 || settings.ai_denoise.enabled {
        return 0;
    }
    let local = settings
        .masks
        .iter()
        .any(|m| m.opacity > 0. && m.adjustments.noise > 0.);
    if ds <= 1 && (denoise::effective_luma_amount(settings.luma_nr) > 0. || local) {
        dct::SUPPORT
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
        if settings.ai_denoise.enabled {
            return Some(None);
        }
        let Some(planes) = head.denoise.as_ref() else {
            return Some(None);
        };
        let color = local.unwrap_or(settings.color_nr);
        let luma = local.unwrap_or(settings.luma_nr);
        let wb = planes.neutral_gains();
        let (pass, luma) = match settings.process_version {
            ProcessVersion::V1 => (
                denoise::DenoiseApply::prepare(planes, color, luma, calib, cancel)?,
                None,
            ),
            ProcessVersion::V2 => {
                let pass = denoise::DenoiseApply::prepare(planes, color, 0., calib, cancel)?
                    .protect_color_edges(raw.metadata.iso);
                let amount = denoise::effective_luma_amount(luma);
                let delta = if amount > 0. {
                    let origin = (head.origin.0 as usize, head.origin.1 as usize);
                    // Measure Y before Color. Its reconstruction preserves Y
                    // except for negative channel clipping at the gamut edge.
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
                        amount * 0.01,
                        raw.metadata.cfa_dims() == (6, 6),
                        cancel,
                    )?)
                } else {
                    None
                };
                (pass, delta)
            }
        };
        Some(Some(Self { pass, luma, wb }))
    }

    #[inline]
    pub(super) fn pixel(&self, head: &WorkingImage, x: usize, y: usize) -> [f32; 3] {
        let index = y * head.width + x;
        let p = self.pass.apply_relative(
            head.origin.0 as usize + x,
            head.origin.1 as usize + y,
            head.cam[index],
        );
        let Some(delta) = &self.luma else {
            return p;
        };
        let d = delta[index];
        [
            (p[0] - d / self.wb[0]).max(0.),
            (p[1] - d).max(0.),
            (p[2] - d / self.wb[1]).max(0.),
        ]
    }
}
