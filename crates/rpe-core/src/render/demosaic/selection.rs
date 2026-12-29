//! Resolution-independent selection, cache identity and fit rendering.
use super::{
    build_working, fill, is_cancelled, roi, CpuRenderer, DecodedRaw, Frame, RenderParams,
    WorkingImage, BAND,
};
use crate::{develop::V2Minor, dng_opcodes::DngLensOpcodes, DevelopSettings, ImageMetadata};
use rayon::prelude::*;
use std::{borrow::Cow, sync::atomic::AtomicBool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::render) enum Head {
    /// Explicit diagnostic heads must stay inspectable with default edits.
    Probe,
    Cached {
        params: RenderParams,
        /// Which V2 rebuilt the fine detail, if any did.
        edge: Option<V2Minor>,
        sampling: GuideSampling,
        lens: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::render) enum GuideSampling {
    #[default]
    Legacy,
    Signed,
    BalancedXTrans,
}

/// How to turn sensor samples into a head. The default is the V1 method.
#[derive(Clone, Copy, Default)]
pub(in crate::render) struct Reconstruction<'a> {
    pub edge: Option<V2Minor>,
    pub sampling: GuideSampling,
    pub lens: Option<&'a DngLensOpcodes>,
}

pub(in crate::render) fn guide_sampling(
    raw: &DecodedRaw,
    params: &RenderParams,
    settings: &DevelopSettings,
) -> GuideSampling {
    // The reconstruction noise estimate is part of the model input.
    // Keep it independent of the downstream edit and process version.
    if params.downsample == 1
        && settings.ai_denoise.requested()
        && settings.ai_denoise.detailed_input()
        && supported(&raw.metadata)
    {
        let (_, _, width, height) = roi(raw);
        return if raw.metadata.cfa_dims() == (6, 6) && width >= 6 && height >= 6 {
            GuideSampling::BalancedXTrans
        } else {
            GuideSampling::Signed
        };
    }
    if params.downsample > 1
        || settings.process_version != crate::ProcessVersion::V2
        || !settings.signed_color_guide
        || !supported(&raw.metadata)
    {
        return GuideSampling::Legacy;
    }
    if settings.balance_xtrans_guide && raw.metadata.cfa_dims() == (6, 6) {
        let (_, _, w, h) = roi(raw);
        if w >= 6 && h >= 6 {
            return GuideSampling::BalancedXTrans;
        }
    }
    GuideSampling::Signed
}

// Accept translated and reflected layouts in either orientation. Validate
// geometry before relying on two-pixel red and blue support at the corners.
pub(super) fn x_trans(pattern: &[u8]) -> bool {
    const TILE: &[u8] = b"GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
    pattern.len() == 36
        && (0..36).any(|origin| {
            [false, true].into_iter().any(|swap| {
                pattern.iter().enumerate().all(|(i, &p)| {
                    let (x, y) = if swap { (i / 6, i % 6) } else { (i % 6, i / 6) };
                    TILE[((origin / 6 + y) % 6) * 6 + (origin + x) % 6] == p
                })
            })
        })
}

/// Sensor layouts supported by the V2 fine-detail reconstruction.
pub fn supported(meta: &ImageMetadata) -> bool {
    meta.is_renderable()
        && (matches!(meta.cfa_pattern.as_str(), "RGGB" | "BGGR" | "GRBG" | "GBRG")
            || x_trans(meta.cfa_pattern.as_bytes()))
}

pub(in crate::render) fn lens_opcodes<'a>(
    raw: &'a DecodedRaw,
    settings: &DevelopSettings,
) -> Option<&'a DngLensOpcodes> {
    raw.lens_opcodes().filter(|_| raw.corrects_lens(settings))
}

fn selected(
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    params: &RenderParams,
) -> Option<V2Minor> {
    // A quick proxy never feeds the model. Only full-resolution AI input
    // and the matching source for Amount need sensor reconstruction.
    let ai = settings.ai_denoise;
    let detailed = ai.requested() && ai.detailed_input() && params.downsample == 1;
    if !(settings.uses_edge_demosaic() || detailed) || !supported(&raw.metadata) {
        return None;
    }
    let (_, _, w, h) = roi(raw);
    let (cw, ch) = raw.metadata.cfa_dims();
    (w >= cw && h >= ch).then_some(if detailed {
        ai.input_version
    } else {
        settings.v2_minor
    })
}

impl WorkingImage {
    /// Reduce an edge-aware whole-photo fit head to a transient zoom background.
    /// Edge-aware pixels are means of complete, non-overlapping sensor blocks.
    /// Use an integer multiple of their scale so each sample has equal weight.
    /// The summation order can change roundoff. Never substitute this for the
    /// settled fit, native window or export.
    pub fn zoom_background(
        &self,
        min_scale: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<(usize, Self)> {
        let Head::Cached {
            params,
            edge: edge @ Some(_),
            lens,
            ..
        } = self.demosaic
        else {
            return None;
        };
        if params.region.is_some()
            || self.downsample <= 1
            || min_scale <= self.downsample
            || is_cancelled(cancel)
            || self.width.checked_mul(self.height)? != self.cam.len()
        {
            return None;
        }
        let factor = min_scale.div_ceil(self.downsample);
        let downsample = self.downsample.checked_mul(factor)?;
        let (width, height) = (self.width / factor, self.height / factor);
        if width == 0 || height == 0 {
            return None;
        }
        let mut cam = vec![[0.; 3]; width * height];
        let divisor = (factor * factor) as f32;
        cam.par_chunks_mut(width)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for j in y * factor..(y + 1) * factor {
                    let start = j * self.width;
                    let columns = self.cam[start..start + width * factor].chunks_exact(factor);
                    for (out, block) in row.iter_mut().zip(columns) {
                        for pixel in block {
                            for c in 0..3 {
                                out[c] += pixel[c];
                            }
                        }
                    }
                }
                for out in row {
                    *out = out.map(|v| v / divisor);
                }
                Some(())
            })?;
        Some((
            downsample,
            Self {
                width,
                height,
                cam,
                downsample,
                demosaic: Head::Cached {
                    params: RenderParams {
                        downsample,
                        region: None,
                    },
                    edge,
                    sampling: GuideSampling::Legacy,
                    lens,
                },
                full_dims: (width, height),
                origin: (0., 0.),
                highlight_cache: Default::default(),
                haze_cache: Default::default(),
                preview_filter: Default::default(),
                denoise: None,
                ai_plate: None,
            },
        ))
    }

    /// For the same RAW, resolution and region, is this head still usable?
    pub fn matches_demosaic(&self, raw: &DecodedRaw, settings: &DevelopSettings) -> bool {
        match self.demosaic {
            Head::Probe => true,
            Head::Cached {
                params,
                edge,
                sampling,
                lens,
            } => {
                // Legacy AI only consumes camera RGB. At zero strength
                // the manual fallback still needs the requested guide.
                edge == selected(raw, settings, &params)
                    && lens == lens_opcodes(raw, settings).is_some()
                    && ((settings.ai_denoise.requested() && !settings.ai_denoise.detailed_input())
                        || sampling == guide_sampling(raw, &params, settings))
            }
        }
    }
}

impl CpuRenderer {
    /// Reconstruction for the AI denoise model, lens-corrected like
    /// the edit it is blended into. An uncorrected plate would show a second,
    /// displaced copy of the photo. Rebuild the plate when
    /// [`DecodedRaw::corrects_lens`] changes.
    pub fn ai_input(
        &self,
        raw: &DecodedRaw,
        params: &RenderParams,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<WorkingImage> {
        if settings.ai_denoise.requested() && settings.ai_denoise.detailed_input() {
            return self.working_image_for_settings(raw, params, settings, cancel);
        }
        let how = Reconstruction {
            lens: lens_opcodes(raw, settings),
            ..Default::default()
        };
        build_working(raw, params, cancel, &self.calibration, how, &mut None)
    }

    /// Build the head needed by the selected process, including fit views.
    /// New AI edits use the same detailed source here and during inference.
    pub fn working_image_for_settings(
        &self,
        raw: &DecodedRaw,
        params: &RenderParams,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<WorkingImage> {
        self.working_image_with_guide(raw, params, settings, cancel, &mut None)
    }

    pub(in crate::render) fn working_image_with_guide(
        &self,
        raw: &DecodedRaw,
        params: &RenderParams,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
        guide: &mut Option<crate::denoise::DenoisePlanes>,
    ) -> Option<WorkingImage> {
        if is_cancelled(cancel) {
            return None;
        }
        let how = Reconstruction {
            edge: selected(raw, settings, params),
            sampling: guide_sampling(raw, params, settings),
            lens: lens_opcodes(raw, settings),
        };
        build_working(raw, params, cancel, &self.calibration, how, guide)
    }
}

/// Public callers may hand a previous head to the tail after changing edits.
/// The interactive cache replaces the stale head instead of taking this path.
pub(in crate::render) fn matching<'a>(
    renderer: &CpuRenderer,
    working: &'a WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: Option<&AtomicBool>,
) -> Option<Cow<'a, WorkingImage>> {
    if is_cancelled(cancel) {
        return None;
    }
    if let Head::Cached { params, .. } = working.demosaic {
        if !working.matches_demosaic(raw, settings) {
            let mut replacement =
                renderer.working_image_for_settings(raw, &params, settings, cancel)?;
            replacement.ai_plate.clone_from(&working.ai_plate);
            return Some(Cow::Owned(replacement));
        }
    }
    Some(Cow::Borrowed(working))
}

/// Reduce the same camera-RGB samples a native render would produce.
/// One tile or band per worker bounds scratch memory even when a fit
/// pixel spans more sensor rows than the band. No native head or full
/// denoise planes are built. Coordinates remain in the whole sensor ROI.
pub(in crate::render) fn reduce(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x, y, width): (usize, usize, usize),
    ds: usize,
    minor: V2Minor,
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let pitch = width.saturating_mul(ds).min(rx + rw - x);
    let group = (BAND / ds).max(1);
    let noise = crate::denoise::NoiseModel::estimate_mosaic(
        (rx, ry, rw, rh),
        raw.metadata.iso,
        frame.bayer,
        |px, py| frame.plane_at(px, py),
        |px, py| frame.signed_at(px, py),
    );
    if frame.bayer
        && minor != V2Minor::V2_0
        && ds <= super::fit::SIDE
        && width * ds == pitch
        && cam.len() / width * ds <= ry + rh - y
    {
        return super::fit::reduce(frame, raw, (x, y, width), ds, noise, cam, cancel);
    }
    cam.par_chunks_mut(width * group)
        .enumerate()
        .try_for_each(|(index, out)| {
            let top = y + index * group * ds;
            let height = (out.len() / width).saturating_mul(ds).min(ry + rh - top);
            let mut pixels = vec![[0.; 3]; pitch * height.min(BAND)];
            for first in (0..height).step_by(BAND) {
                if is_cancelled(cancel) {
                    return None;
                }
                let rows = &mut pixels[..pitch * (height - first).min(BAND)];
                let area = (x, top + first, pitch);
                fill(frame, raw, area, minor, noise, rows, cancel)?;
                for (j, row) in rows.chunks_exact(pitch).enumerate() {
                    let base = (first + j) / ds * width;
                    for (dst, block) in out[base..].iter_mut().zip(row.chunks(ds)) {
                        for p in block {
                            for (value, c) in dst.iter_mut().zip(p) {
                                *value += c;
                            }
                        }
                    }
                }
            }
            // Non-integral last blocks are discarded by build_working. A
            // one-pixel head can still be narrower or shorter than the scale.
            let n = (ds.min(pitch) * ds.min(height)) as f32;
            for pixel in out {
                for value in pixel {
                    *value /= n;
                }
            }
            Some(())
        })
}
