//! Resolution-independent selection, cache identity and fit rendering.
use super::{
    build_working, fill, is_cancelled, roi, x_trans, CpuRenderer, DecodedRaw, Frame, RenderParams,
    WorkingImage, BAND,
};
use crate::{DevelopSettings, ImageMetadata};
use rayon::prelude::*;
use std::{borrow::Cow, sync::atomic::AtomicBool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::render) enum Head {
    /// Explicit diagnostic heads must stay inspectable with default edits.
    Probe,
    Cached(RenderParams, bool),
}

/// Sensor layouts supported by the V2 fine-detail reconstruction.
pub fn supported(meta: &ImageMetadata) -> bool {
    meta.is_renderable()
        && (matches!(meta.cfa_pattern.as_str(), "RGGB" | "BGGR" | "GRBG" | "GBRG")
            || x_trans(meta.cfa_pattern.as_bytes()))
}

fn selected(raw: &DecodedRaw, settings: &DevelopSettings) -> bool {
    if !settings.uses_edge_demosaic() || !supported(&raw.metadata) {
        return false;
    }
    let (_, _, w, h) = roi(raw);
    let (cw, ch) = raw.metadata.cfa_dims();
    w >= cw && h >= ch
}

impl WorkingImage {
    /// Only the standard native 6×6 reconstruction averages a sliding box.
    /// Explicit edge probes can carry that sensor layout with the switch off.
    pub(in crate::render) fn uses_six_pixel_box(&self, raw: &DecodedRaw) -> bool {
        self.downsample == 1
            && matches!(self.demosaic, Head::Cached(_, false))
            && raw.metadata.cfa_dims() == (6, 6)
    }

    /// For the same RAW, resolution and region, is this head still usable?
    pub fn matches_demosaic(&self, raw: &DecodedRaw, settings: &DevelopSettings) -> bool {
        match self.demosaic {
            Head::Probe => true,
            Head::Cached(_, edge) => edge == selected(raw, settings),
        }
    }
}

impl CpuRenderer {
    /// Build the head needed by the selected process, including fit views.
    /// AI's model input is always the standard reconstruction.
    pub fn working_image_for_settings(
        &self,
        raw: &DecodedRaw,
        params: &RenderParams,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<WorkingImage> {
        if is_cancelled(cancel) {
            return None;
        }
        if selected(raw, settings) {
            build_working::<true>(raw, params, cancel, &self.calibration)
        } else {
            self.working_image(raw, params, cancel)
        }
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
    if let Head::Cached(params, _) = working.demosaic {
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
/// One band per worker bounds scratch memory even when a single fit
/// pixel spans more sensor rows than the band. No native head or full
/// denoise planes are built. Coordinates remain in the whole sensor ROI.
pub(in crate::render) fn reduce(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x, y, width): (usize, usize, usize),
    ds: usize,
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let pitch = width.saturating_mul(ds).min(rx + rw - x);
    let group = (BAND / ds).max(1);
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
                fill(frame, raw, (x, top + first, pitch), rows, cancel)?;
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
