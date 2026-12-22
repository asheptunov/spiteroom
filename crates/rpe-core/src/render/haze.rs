//! Whole-frame V2 Dehaze, sampled at the same sensor positions at every zoom.
use super::*;
use std::sync::Arc;
mod cache;
mod field;
mod mist;
mod removal;
pub(super) use cache::Cache;
use field::Field;
use mist::Mist;

/// Keep endpoints stable during removal. Adding haze lifts black, with
/// stronger desaturation in bright areas and at the end of the slider.
fn display_response(rgb: [f32; 3], strength: f32, mist: Option<Mist>) -> [f32; 3] {
    if strength == 0. {
        return rgb;
    }
    let [r, g, b] = rgb;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let (lift, gain) = if strength > 0. {
        (
            -strength * y * (1. - y) * (0.44 + 0.6 * y),
            1. + strength * (0.16 + 1.1 * y) * (1. + 0.25 * strength),
        )
    } else {
        let a = -strength;
        (
            a * (1. - y) * (0.18 + 0.5 * y) * (1. + 0.25 * a),
            (1. - a * (0.15 + 0.5 * y + 0.45 * a)).max(0.),
        )
    };
    let mut target = (y + lift).clamp(0., 1.);
    let mut gain = gain;
    if let Some(mist) = mist.filter(|_| strength < 0.) {
        (target, gain) = mist.adjust(-strength, y, r.max(g).max(b), target, gain);
    }
    let mut bounded = bounded_gain(rgb, y, target, gain);
    if strength > 0. {
        if let Some(removal) = mist.and_then(|m| m.removal) {
            (target, bounded) = removal.adjust(rgb, y, strength, target, bounded);
        }
    }
    rgb.map(|v| (target + (v - y) * bounded).clamp(0., 1.))
}

#[inline]
fn bounded_gain(rgb: [f32; 3], y: f32, target: f32, gain: f32) -> f32 {
    // One common gain avoids shifting hue at the output boundary.
    let mut bounded = gain;
    for channel in rgb {
        let d = channel - y;
        if d * bounded > 1. - target {
            bounded = (1. - target) / d;
        } else if d * bounded < -target {
            bounded = -target / d;
        }
    }
    bounded
}

fn measure(
    raw: &DecodedRaw,
    pipeline: &DisplayPipeline,
    scene: bool,
    head: &WorkingImage,
    cancel: Option<&AtomicBool>,
) -> Option<(Field, Option<Mist>)> {
    if raw.samples.is_empty() || raw.samples.len() < raw.width.checked_mul(raw.height)? {
        return None;
    }
    let (left, top, w, h) = roi(raw);
    let frame = Frame::new(raw);
    // Complete CFA periods include every plane, including on X-Trans.
    // The map is always anchored to the complete source. Never build a
    // second native working image (or native NR planes) for a crop.
    let block = frame.cfa_period().max(4).min(w).min(h).max(1);
    let step = w.max(h).div_ceil(field::LIMIT).max(block);
    let (nx, ny) = ((w / step).max(1), (h / step).max(1));
    let center = |i: usize, size: usize, n: usize| {
        i * size / n + ((i + 1) * size / n - i * size / n).saturating_sub(block) / 2
    };
    let mut samples = vec![[0.; 3]; nx * ny];
    let mut brightness = vec![0.; if scene { nx * ny } else { 0 }];
    // Wide Linear needs the camera samples before matrix conversion.
    // Other profiles can compute brightness from the field input while
    // its independent atmospheric fit runs.
    let wide = scene && pipeline.working_space == color::WorkingSpace::LinearProPhoto;
    let luma = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let row = |y: usize, pixels: &mut [[f32; 3]], light: &mut [f32]| {
        if is_cancelled(cancel) {
            return None;
        }
        let sy = top + center(y, h, ny);
        for (x, sample) in pixels.iter_mut().enumerate() {
            let sx = left + center(x, w, nx);
            let camera = frame.demosaic_block(sx, sy, block);
            let linear = pipeline.linear_rgb(camera);
            *sample = linear;
            if !light.is_empty() {
                light[x] = luma(pipeline.wide_pixel(head, (0, 0), camera, None, None, &[]));
            }
        }
        Some(())
    };
    // Assign each sensor row a fixed slot. Scene statistics must not depend
    // on how the preview or export pool schedules its workers.
    let rows = samples.par_chunks_mut(nx).enumerate();
    if wide {
        rows.zip(brightness.par_chunks_mut(nx))
            .try_for_each(|((y, pixels), light)| row(y, pixels, light))?;
    } else {
        rows.try_for_each(|(y, pixels)| row(y, pixels, &mut []))?;
    }
    let space = if pipeline.dcp.is_some() {
        color::WorkingSpace::LinearProPhoto
    } else {
        pipeline.working_space
    };
    let fit = || Field::fit(nx, ny, space.to_xyz_matrix()[1], &samples, cancel);
    if scene {
        let estimate = || {
            if !wide {
                brightness
                    .par_chunks_mut(nx)
                    .zip(samples.par_chunks(nx))
                    .try_for_each(|(light, row)| {
                        if is_cancelled(cancel) {
                            return None;
                        }
                        for (dst, &linear) in light.iter_mut().zip(row) {
                            *dst = luma(pipeline.adjust(pipeline.finish_linear(linear, None)));
                        }
                        Some(())
                    })?;
            }
            if is_cancelled(cancel) {
                return None;
            }
            // Save both responses from this sort for drags through zero.
            Some(Mist::fit(brightness, true))
        };
        let (field, mist) = rayon::join(fit, estimate);
        Some((field?, Some(mist?)))
    } else {
        Some((fit()?, None))
    }
}

pub(super) struct Pass {
    field: Arc<Field>,
    mist: Option<Mist>,
    origin: (f32, f32),
    scale: [f32; 2],
    global: f32,
}

impl Pass {
    pub(super) fn prepare(
        head: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        pipeline: &DisplayPipeline,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Self>> {
        if !settings.uses_spatial_dehaze()
            || (settings.dehaze == 0.
                && !settings
                    .masks
                    .iter()
                    .any(|m| m.opacity > 0. && m.adjustments.dehaze != 0.))
        {
            return Some(None);
        }
        let (_, _, w, h) = roi(raw);
        let adding = settings.scene_haze
            && (settings.dehaze < 0.
                || settings
                    .masks
                    .iter()
                    .any(|m| m.opacity > 0. && m.adjustments.dehaze < 0.));
        let clearing = settings.scene_dehaze
            && settings.scene_haze
            && (settings.dehaze > 0.
                || settings
                    .masks
                    .iter()
                    .any(|m| m.opacity > 0. && m.adjustments.dehaze > 0.));
        let scene = adding || clearing;
        let (field, mut mist) =
            head.haze_cache
                .resolve(pipeline, settings.profile, scene, cancel, || {
                    measure(raw, pipeline, scene, head, cancel)
                })?;
        // A saved negative-only scene response must keep its original
        // positive curve even when global and local amounts disagree.
        if !clearing {
            if let Some(mist) = &mut mist {
                mist.removal = None;
            }
        }
        Some(Some(Self {
            field,
            mist,
            origin: head.origin,
            scale: [w, h].map(|size| head.downsample as f32 / size as f32),
            global: settings.dehaze,
        }))
    }

    #[inline]
    pub(super) fn sample(&self, x: usize, y: usize, delta: f32) -> Sample<'_> {
        Sample {
            pass: self,
            uv: [
                (self.origin.0 + x as f32 + 0.5) * self.scale[0],
                (self.origin.1 + y as f32 + 0.5) * self.scale[1],
            ],
            amount: (self.global + delta).clamp(-100., 100.),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Sample<'a> {
    pass: &'a Pass,
    uv: [f32; 2],
    amount: f32,
}

impl Sample<'_> {
    #[inline]
    pub(super) fn linear(self, rgb: [f32; 3]) -> [f32; 3] {
        // Inverting the full veil overcorrects silhouettes. Most of the
        // added scattering for negative amounts comes from display_response.
        let optical = self.amount
            * if self.amount > 0. {
                0.25
            } else if self.pass.mist.is_some() {
                1. / 64.
            } else {
                1. / 32.
            };
        self.pass.field.apply(self.uv, rgb, optical)
    }
    #[inline]
    pub(super) fn display(self, rgb: [f32; 3]) -> [f32; 3] {
        display_response(rgb, self.amount * 0.01, self.pass.mist)
    }
}

#[cfg(test)]
#[path = "haze/tests.rs"]
mod tests;
