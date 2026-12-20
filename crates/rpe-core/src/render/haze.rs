//! Explicit, headless atmospheric-scattering candidate (#495). Neither the
//! renderer nor a process version selects this path. See docs/spatial-haze.md.
use super::*;
mod field;
pub use field::Field;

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

/// A single settings-aware preparation for repeated Dehaze slider comparisons.
/// The RAW and head must be from the same source. Other settings are frozen;
/// the global Dehaze amount is supplied at render time.
pub struct Candidate<'a> {
    raw: &'a DecodedRaw,
    head: &'a WorkingImage,
    settings: &'a DevelopSettings,
    pipeline: DisplayPipeline<'a>,
    scene: Option<scene_mapping::Mapping>,
    denoise: Option<ManualNr<'a>>,
    sharpen: Option<SharpenPass>,
    field: Field,
    scale: [f32; 2],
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
    Field::fit(nx, ny, &samples, cancel)
}

impl<'a> Candidate<'a> {
    /// Accept global adjustments and Dehaze-only local masks. Returns None
    /// on cancellation, bad source data or unsupported mixed local edits.
    pub fn prepare(
        cpu: &'a CpuRenderer,
        head: &'a WorkingImage,
        raw: &'a DecodedRaw,
        settings: &'a DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        for mask in &settings.masks {
            let mut other = mask.adjustments.clone();
            other.dehaze = 0.;
            if !other.is_identity() {
                return None;
            }
        }
        if is_cancelled(cancel) {
            return None;
        }
        // Never stack spatial haze on the calibrated display LUT or its
        // chroma term. Both experiments see the exact same base look.
        let mut base = settings.clone();
        base.dehaze = 0.;
        let calib = &cpu.calibration;
        let pipeline = DisplayPipeline::new(raw, &base, cpu).ok()?;
        let scene = scene_mapping::Mapping::prepare(head, raw, &base, None, cancel)?;
        let field = measure(raw, &pipeline, cancel)?;
        let denoise = ManualNr::prepare(head, raw, settings, calib, None, cancel)?;
        let sharpen = SharpenPass::for_render(settings, calib, head);
        let (_, _, w, h) = roi(raw);
        let scale = [w, h].map(|n| head.downsample as f32 / n as f32);
        Some(Self {
            raw,
            head,
            settings,
            pipeline,
            scene,
            denoise,
            sharpen,
            field,
            scale,
        })
    }

    pub fn field(&self) -> &Field {
        &self.field
    }

    #[inline]
    fn pixel(&self, x: usize, y: usize, amount: f32) -> [f32; 3] {
        let head = self.head;
        let camera = match &self.denoise {
            Some(pass) => denoised_camera_pixel(head, pass, x, y),
            None => ai_camera_pixel(head, self.settings, x, y),
        };
        let scene = self.scene.as_ref();
        let camera = scene.map_or(camera, |s| s.apply(x, y, camera));
        let uv = [
            (head.origin.0 + x as f32 + 0.5) * self.scale[0],
            (head.origin.1 + y as f32 + 0.5) * self.scale[1],
        ];
        // Inverting the full optical veil is too aggressive near silhouettes.
        // A negative amount already adds scattering in the display response.
        let amount = amount.clamp(-100., 100.);
        let optical = amount * if amount > 0. { 0.25 } else { 1. / 32. };
        let linear = self
            .field
            .apply(uv, self.pipeline.linear_rgb(camera), optical);
        display_response(
            self.pipeline
                .adjust(self.pipeline.finish_linear(linear, scene)),
            amount * 0.01,
        )
    }

    /// Render a global amount (-100..=100). A full-coverage local mask
    /// produces the same response as the global slider. As for the ordinary
    /// working-image API, allow for NR/sharpening support around region edges.
    pub fn render(&self, amount: f32, cancel: Option<&AtomicBool>) -> Option<RenderedImage> {
        if !amount.is_finite() || is_cancelled(cancel) {
            return None;
        }
        let (width, height) = (self.head.width, self.head.height);
        let masks = &self.settings.masks;
        // Only range and auto masks require an additional global display
        // buffer. Compute it from this candidate before local edits.
        let mut pre_local = None;
        if masks.iter().any(Mask::needs_pixels) {
            let mut pixels = Vec::with_capacity(width * height);
            for y in 0..height {
                if is_cancelled(cancel) {
                    return None;
                }
                pixels.extend((0..width).map(|x| self.pixel(x, y, amount)));
            }
            pre_local = Some(pixels);
        }
        let mut local: Option<Vec<f32>> = None;
        for mask in masks {
            if is_cancelled(cancel) {
                return None;
            }
            let weight = mask.opacity.clamp(0., 1.) * mask.adjustments.dehaze;
            if weight == 0. {
                continue;
            }
            let coverage = resolve_mask_coverage(
                mask,
                self.head,
                self.raw,
                self.settings,
                pre_local.as_deref(),
            );
            let delta = local.get_or_insert_with(|| vec![0.; width * height]);
            for (value, c) in delta.iter_mut().zip(coverage) {
                *value += weight * c;
            }
        }
        drop(pre_local);
        let mut rgba = vec![0; width * height * 4];
        rgba.par_chunks_mut(width * 4)
            .enumerate()
            .for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return;
                }
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let value = amount + local.as_ref().map_or(0., |v| v[y * width + x]);
                    let rgb = self.pixel(x, y, value);
                    pixel[..3].copy_from_slice(&rgb.map(|v| (v * 255. + 0.5) as u8));
                    pixel[3] = 255;
                }
            });
        if is_cancelled(cancel) {
            return None;
        }
        let mut image = RenderedImage {
            width,
            height,
            rgba,
        };
        if let Some(pass) = &self.sharpen {
            pass.apply(&mut image, cancel)?;
        }
        Some(apply_geometry(
            image,
            self.raw.metadata.orientation,
            self.settings,
        ))
    }
}

#[cfg(test)]
mod tests;
