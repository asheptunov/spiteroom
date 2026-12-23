//! Whole-frame log luminance guide for local recovery.
use super::super::smoothstep;
use super::{
    is_cancelled, stops, AtomicBool, Curve, DecodedRaw, DevelopSettings, Frame, WorkingImage,
};
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

#[path = "scene_tone_ordered.rs"]
mod ordered;
use ordered::Ordered;

const LOCAL_STRENGTH: f32 = 0.85;
const BRIGHT_WEIGHT: f32 = 0.15;

// Each diagonal preserves a monotone ramp, but rejects a narrow stripe at
// the center. Average the two medians to avoid favoring one orientation.
fn texture_guide(center: f32, [a, b, c, d]: [f32; 4]) -> f32 {
    let lo = a.min(b);
    let hi = a.max(b);
    let other_lo = c.min(d);
    let other_hi = c.max(d);
    let filtered = 0.5 * (center.clamp(lo, hi) + center.clamp(other_lo, other_hi));
    // The sensor phase can shift an edge's block mean, particularly on
    // X-Trans. Keep the old guide at strong edges and near sensor black.
    let span = hi.max(other_hi).max(center) - lo.min(other_lo).min(center);
    let shadow = smoothstep(-10., -8., center.min(filtered));
    center + (filtered - center) * shadow * (1. - smoothstep(1., 1.6, span))
}

#[derive(Debug)]
pub(in crate::render) struct Field {
    values: Vec<f32>,
    channels: Vec<[f32; 3]>,
    width: usize,
    height: usize,
}

impl Field {
    fn sample(
        raw: &DecodedRaw,
        wb: [f32; 3],
        median: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let (left, top, w, h) = crate::render::roi(raw);
        if w == 0 || h == 0 {
            return None;
        }
        let frame = Frame::new(raw);
        let block = frame.cfa_period().max(4).min(w).min(h).max(1);
        // Use the same sensor grid across preview scales, native zoom and masks.
        let step = w.max(h).div_ceil(256).max(block);
        let (width, height) = ((w / step).max(1), (h / step).max(1));
        let axis = |i: usize, n: usize, size: usize| {
            let start = i * size / n;
            let span = (i + 1) * size / n - start;
            let margin = (span - block) / 2;
            (start + margin, margin.min((span + 1) / 3))
        };
        let columns: Vec<_> = (0..width).map(|x| axis(x, width, w)).collect();
        let mut values = vec![0.; width * height];
        let xtrans = frame.cfa_period() == 6;
        let mut channels = vec![[0.; 3]; if xtrans { width * height } else { 0 }];
        let row = |y: usize, values: &mut [f32], channels: &mut [[f32; 3]]| {
            if is_cancelled(cancel) {
                return None;
            }
            let (cy, dy) = axis(y, height, h);
            let sy = top + cy;
            for (x, &(cx, dx)) in columns.iter().enumerate() {
                let sx = left + cx;
                let rgb = frame.demosaic_block(sx, sy, block);
                if xtrans {
                    // Highlight evidence still uses the exact original block.
                    channels[x] = rgb;
                }
                let center = stops(rgb, wb);
                values[x] = if median && dx > 0 && dy > 0 && center > -10. {
                    let at = |x, y| stops(frame.demosaic_block(x, y, block), wb);
                    texture_guide(
                        center,
                        [
                            at(sx - dx, sy - dy),
                            at(sx + dx, sy + dy),
                            at(sx - dx, sy + dy),
                            at(sx + dx, sy - dy),
                        ],
                    )
                } else {
                    center
                };
            }
            Some(())
        };
        if !median || width * height < 1024 {
            for (y, values) in values.chunks_mut(width).enumerate() {
                let channels = if xtrans {
                    &mut channels[y * width..(y + 1) * width]
                } else {
                    &mut []
                };
                row(y, values, channels)?;
            }
        } else if xtrans {
            values
                .par_chunks_mut(width)
                .zip(channels.par_chunks_mut(width))
                .enumerate()
                .try_for_each(|(y, (v, c))| row(y, v, c))?;
        } else {
            values
                .par_chunks_mut(width)
                .enumerate()
                .try_for_each(|(y, v)| row(y, v, &mut []))?;
        }
        if xtrans {
            channels = Self::smooth_channels(&channels, width, height, cancel)?;
        }
        (!is_cancelled(cancel)).then_some(Self {
            values,
            channels,
            width,
            height,
        })
    }

    // A single CFA block under a grid point may be the same sample used by a
    // small preview. Average similar neighbors once, so sensor noise doesn't
    // move a bright pixel back and forth across the recovery shoulder.
    fn smooth_channels(
        source: &[[f32; 3]],
        width: usize,
        height: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<Vec<[f32; 3]>> {
        let mut channels = source.to_vec();
        for y in 0..height {
            if is_cancelled(cancel) {
                return None;
            }
            for x in 0..width {
                let k = y * width + x;
                let rgb = source[k];
                if rgb.into_iter().all(|v| v < 0.82) {
                    continue;
                }
                let mut sum = [0.; 3];
                let mut count = 0.;
                for j in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for i in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        let q = source[j * width + i];
                        for c in 0..3 {
                            let d = q[c] - rgb[c];
                            sum[c] += d * (1. - smoothstep(0.03, 0.08, d.abs()))
                        }
                        count += 1.;
                    }
                }
                channels[k] = std::array::from_fn(|c| rgb[c] + sum[c] / count);
            }
        }
        Some(channels)
    }
}

#[derive(Clone, Copy)]
pub(in crate::render) struct Guide<'a> {
    field: &'a Field,
    origin: (f32, f32),
    scale: [f32; 2],
    strengths: [f32; 2],
    separate: bool,
    ordered: Option<Ordered>,
}

#[cfg(test)]
#[path = "scene_tone_controls_tests.rs"]
mod controls;

#[cfg(test)]
#[path = "scene_tone_ordered_tests.rs"]
mod ordered_tests;

impl<'a> Guide<'a> {
    pub(in crate::render) fn prepare(
        head: &WorkingImage,
        raw: &DecodedRaw,
        cache: &'a OnceLock<Arc<Field>>,
        curve: Curve,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let field = if let Some(existing) = cache.get() {
            existing
        } else {
            let sampled = Field::sample(
                raw,
                curve.anchors.wb,
                settings.adaptive_tone_version.median_guide(),
                cancel,
            )?;
            cache.get_or_init(|| Arc::new(sampled))
        };
        let (_, _, w, h) = crate::render::roi(raw);
        let dx = field.width as f32 * head.downsample as f32 / w as f32;
        let dy = field.height as f32 * head.downsample as f32 / h as f32;
        let revision = settings.adaptive_tone_version;
        let separate = revision.supports_fixed_recovery();
        let ordered = revision
            .ordered_recovery()
            .then(|| Ordered::new(curve, raw, settings));
        Some(Self {
            field,
            origin: head.origin,
            scale: [dx, dy],
            strengths: Self::strengths(curve, separate),
            separate,
            ordered,
        })
    }

    pub(in crate::render) fn for_curve(self, curve: Curve) -> Self {
        // Coverage changes only the two amounts. The ordered surface already
        // contains the strengths at its corners for this frame.
        if self.ordered.is_some() && curve.highlight_cut > 0. && curve.toe_lift > 0. {
            return self;
        }
        Self {
            strengths: Self::strengths(curve, self.separate),
            ..self
        }
    }

    fn strengths(curve: Curve, separate: bool) -> [f32; 2] {
        // When both controls brighten or both darken, the expanding
        // ramp is pointwise. Sharing the local shift would let it move
        // when the other slider changes, even outside that slider's range.
        if separate {
            if curve.lift > 0. && curve.recover > 0. {
                return [LOCAL_STRENGTH, 0.];
            }
            if curve.lift < 0. && curve.recover < 0. {
                return [0., LOCAL_STRENGTH * BRIGHT_WEIGHT];
            }
        }
        [Self::strength(curve); 2]
    }

    fn strength(curve: Curve) -> f32 {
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
        let weight = (curve.lift.max(0.) + BRIGHT_WEIGHT * (-curve.recover).max(0.))
            / (curve.lift.abs() + curve.recover.abs()).max(f32::EPSILON);
        // Restore local texture progressively as both controls come in.
        // The same bound on the guide still applies to the new slopes.
        let weight = weight + (1. - weight) * curve.joint;
        // The range kernel below has derivative in [-1/4, 1]. Keep
        // peak * (1 + strength / 4) < 1 to prevent brightness reversals.
        // Leave margin at the bound and favor texture in lifted shadows.
        (3.9 * (1. - peak) / peak).clamp(0., LOCAL_STRENGTH) * weight
    }

    #[inline]
    fn grid(&self, x: usize, y: usize) -> (usize, usize, f32, f32) {
        let f = self.field;
        let u = ((self.origin.0 + x as f32 + 0.5) * self.scale[0] - 0.5)
            .clamp(0., (f.width - 1) as f32);
        let v = ((self.origin.1 + y as f32 + 0.5) * self.scale[1] - 0.5)
            .clamp(0., (f.height - 1) as f32);
        let i = u as usize;
        let j = v as usize;
        let fx = u - i as f32;
        let fy = v - j as f32;
        (i, j, fx, fy)
    }

    pub(in crate::render) fn shoulder(&self, x: usize, y: usize, camera: [f32; 3]) -> [f32; 3] {
        let f = self.field;
        let (i, j, fx, fy) = self.grid(x, y);
        if f.channels.is_empty() {
            return camera;
        }
        let k = j * f.width;
        let n = (j + 1).min(f.height - 1) * f.width;
        let m = (i + 1).min(f.width - 1);
        // Do not spread a clipped signal across an edge. Smooth only the
        // confidence estimate, never the measured channels themselves.
        std::array::from_fn(|c| {
            let weight = |v: f32| {
                let d = v - camera[c];
                d * (1. - smoothstep(0.04, 0.10, d.abs()))
            };
            let row = |r: usize| {
                weight(f.channels[r + i][c]) * (1. - fx) + weight(f.channels[r + m][c]) * fx
            };
            camera[c] + 0.9 * (row(k) * (1. - fy) + row(n) * fy)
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
        let f = self.field;
        let (i, j, fx, fy) = self.grid(x, y);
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
        let delta = a + (b - a) * fy;
        let [dark, bright] = self.strengths;
        let gain = match self.ordered {
            Some(ordered) => ordered.log_gain(curve, ev, delta, self.strengths).exp2(),
            None => curve.gain_at(ev + dark * delta, ev + bright * delta),
        };
        camera.map(|v| v * gain)
    }
}

#[cfg(test)]
#[path = "scene_tone_local_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scene_tone_pattern_tests.rs"]
mod pattern_tests;
