//! Whole-frame log luminance guide for local recovery.
use super::{is_cancelled, stops, AtomicBool, Curve, DecodedRaw, Frame, WorkingImage};
use std::sync::{Arc, OnceLock};

#[derive(Debug)]
pub(in crate::render) struct Field {
    values: Vec<f32>,
    width: usize,
    height: usize,
}

impl Field {
    fn sample(raw: &DecodedRaw, wb: [f32; 3], cancel: Option<&AtomicBool>) -> Option<Self> {
        let (left, top, w, h) = crate::render::roi(raw);
        if w == 0 || h == 0 {
            return None;
        }
        let frame = Frame::new(raw);
        let block = frame.cfa_period().max(4).min(w).min(h).max(1);
        // One complete CFA block per cell. The sensor grid stays the
        // same across preview scales, native zoom and masks.
        let step = w.max(h).div_ceil(256).max(block);
        let (width, height) = ((w / step).max(1), (h / step).max(1));
        let center = |i: usize, n: usize, size: usize| {
            i * size / n + ((i + 1) * size / n - i * size / n - block) / 2
        };
        let mut values = Vec::with_capacity(width * height);
        for y in 0..height {
            if is_cancelled(cancel) {
                return None;
            }
            let sy = top + center(y, height, h);
            for x in 0..width {
                let sx = left + center(x, width, w);
                values.push(stops(frame.demosaic_block(sx, sy, block), wb));
            }
        }
        (!is_cancelled(cancel)).then_some(Self {
            values,
            width,
            height,
        })
    }
}

pub(in crate::render) struct Guide {
    field: Arc<Field>,
    origin: (f32, f32),
    scale: [f32; 2],
    strength: f32,
}

impl Guide {
    pub(in crate::render) fn prepare(
        head: &WorkingImage,
        raw: &DecodedRaw,
        cache: &OnceLock<Arc<Field>>,
        curve: Curve,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let field = if let Some(existing) = cache.get() {
            Arc::clone(existing)
        } else {
            let sampled = Field::sample(raw, curve.anchors.wb, cancel)?;
            Arc::clone(cache.get_or_init(|| Arc::new(sampled)))
        };
        let (_, _, w, h) = crate::render::roi(raw);
        let dx = field.width as f32 * head.downsample as f32 / w as f32;
        let dy = field.height as f32 * head.downsample as f32 / h as f32;
        // Bound the steepest compression where the two ramps overlap.
        // Their slope magnitudes are parabolas with these peaks and curvatures.
        let a = curve.lift.max(0.) * 1.5 / 4.6;
        let b = (-curve.recover).max(0.) * 1.5 / 3.9;
        let u = 4. * a / (4.6 * 4.6);
        let v = 4. * b / (3.9 * 3.9);
        let d = curve.anchors.high - 0.75 - (curve.anchors.low + 1.5);
        let peak = (a + b - u * v * d * d / (u + v).max(f32::EPSILON))
            .max(a)
            .max(b)
            .max(0.3);
        let weight = (curve.lift.max(0.) + 0.15 * (-curve.recover).max(0.))
            / (curve.lift.abs() + curve.recover.abs()).max(f32::EPSILON);
        // The range kernel below has derivative in [-1/4, 1]. Keep
        // peak * (1 + strength / 4) < 1 to prevent brightness reversals.
        // Leave margin at the bound and favor texture in lifted shadows.
        let strength = (3.9 * (1. - peak) / peak).clamp(0., 0.85) * weight;
        Some(Self {
            field,
            origin: head.origin,
            scale: [dx, dy],
            strength,
        })
    }
    #[inline]
    pub(in crate::render) fn apply(
        &self,
        curve: Curve,
        x: usize,
        y: usize,
        camera: [f32; 3],
    ) -> [f32; 3] {
        let ev = stops(camera, curve.anchors.wb);
        let f = &self.field;
        let u = ((self.origin.0 + x as f32 + 0.5) * self.scale[0] - 0.5)
            .clamp(0., (f.width - 1) as f32);
        let v = ((self.origin.1 + y as f32 + 0.5) * self.scale[1] - 0.5)
            .clamp(0., (f.height - 1) as f32);
        let i = u as usize;
        let j = v as usize;
        let fx = u - i as f32;
        let fy = v - j as f32;
        // Nearby brightnesses share a gain. A wide brightness gap gets
        // very little weight to prevent halos along hard edges.
        let shift = |t: f32| {
            let d = t - ev;
            const RANGE_EV: f32 = 0.8;
            let q = 1. + (1. / (RANGE_EV * RANGE_EV)) * d * d;
            d / (q * q)
        };
        let row = |y: usize| {
            let k = y * f.width;
            let a = shift(f.values[k + i]);
            let b = shift(f.values[k + (i + 1).min(f.width - 1)]);
            a + (b - a) * fx
        };
        let a = row(j);
        let b = row((j + 1).min(f.height - 1));
        let gain = curve.gain(ev + self.strength * (a + (b - a) * fy));
        camera.map(|v| v * gain)
    }
}

#[cfg(test)]
#[path = "scene_tone_local_tests.rs"]
mod tests;
