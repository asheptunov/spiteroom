//! Whole-frame V2 Dehaze, sampled at the same sensor positions at every zoom.
use super::*;
mod field;
use field::Field;

/// Keep endpoints stable during removal. Adding haze lifts black, with
/// stronger desaturation in bright areas and at the end of the slider.
fn display_response(rgb: [f32; 3], strength: f32) -> [f32; 3] {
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
    let target = (y + lift).clamp(0., 1.);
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
    rgb.map(|v| (target + (v - y) * bounded).clamp(0., 1.))
}

fn measure(
    raw: &DecodedRaw,
    pipeline: &DisplayPipeline,
    cancel: Option<&AtomicBool>,
) -> Option<Field> {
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
    let mut samples = Vec::with_capacity(nx * ny);
    for y in 0..ny {
        if is_cancelled(cancel) {
            return None;
        }
        let sy = top + center(y, h, ny);
        for x in 0..nx {
            let sx = left + center(x, w, nx);
            samples.push(pipeline.linear_rgb(frame.demosaic_block(sx, sy, block)));
        }
    }
    let space = if pipeline.dcp.is_some() {
        color::WorkingSpace::LinearProPhoto
    } else {
        pipeline.working_space
    };
    Field::fit(nx, ny, space.to_xyz_matrix()[1], &samples, cancel)
}

pub(super) struct Pass {
    field: Field,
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
        Some(Some(Self {
            field: measure(raw, pipeline, cancel)?,
            origin: head.origin,
            scale: [w, h].map(|size| head.downsample as f32 / size as f32),
            global: settings.dehaze,
        }))
    }

    #[inline]
    pub(super) fn sample(&self, x: usize, y: usize, delta: f32) -> Sample<'_> {
        Sample {
            field: &self.field,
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
    field: &'a Field,
    uv: [f32; 2],
    amount: f32,
}

impl Sample<'_> {
    #[inline]
    pub(super) fn linear(self, rgb: [f32; 3]) -> [f32; 3] {
        // Inverting the full veil overcorrects silhouettes. Most of the
        // added scattering for negative amounts comes from display_response.
        let optical = self.amount * if self.amount > 0. { 0.25 } else { 1. / 32. };
        self.field.apply(self.uv, rgb, optical)
    }
    #[inline]
    pub(super) fn display(self, rgb: [f32; 3]) -> [f32; 3] {
        display_response(rgb, self.amount * 0.01)
    }
}

#[cfg(test)]
mod tests;
