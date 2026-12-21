//! Shared SDR gamut mapping and explicit, headless ProPhoto comparisons.
//! V2 Linear uses the same radial mapping with its own highlight response.
//! See documentation/render-pipeline.md for limitations and the output mapping.

use super::*;
use color::WorkingSpace;

mod camera;
pub use camera::render_camera_working;

const WIDE: WorkingSpace = WorkingSpace::LinearProPhoto;

/// Output decisions per pixel, before gamma encoding or capture sharpening.
#[derive(Debug, Clone, Copy)]
pub struct Mapped {
    pub linear_srgb: [f32; 3],
    pub rolled_off: bool,
    pub compressed: bool,
    /// A nonblack color with nonpositive luminance cannot be represented on
    /// an additive display at that luminance. This pixel becomes black.
    pub mapped_to_black: bool,
}

/// Counts refer to the input head, before crop and orientation, and may overlap.
#[derive(Debug, Default, Clone, Copy)]
pub struct Diagnostics {
    pub rolled_off: usize,
    pub compressed: usize,
    pub mapped_to_black: usize,
}

pub struct Trial {
    pub image: RenderedImage,
    /// Absent for the unchanged standard renderer.
    pub diagnostics: Option<Diagnostics>,
}

// Unit slope up to the knee, asymptotically approaching one beyond it.
fn shoulder(value: f64, knee: f64) -> f64 {
    let d = value - knee;
    if d <= 0.0 {
        value
    } else {
        knee + d / (1.0 + d / (1.0 - knee))
    }
}

/// Linear ProPhoto D50 → bounded linear sRGB D65. Compress along the ray
/// from the equal-Y neutral to the color. This preserves linear RGB hue,
/// including across both boundaries at once. Use f64 for the ray so almost
/// cancelling signed channels and very bright samples don't overflow.
pub fn compress_output(prophoto: [f32; 3]) -> Result<Mapped> {
    compress(prophoto, 0.9, 0.85, f64::max)
}

pub(super) fn compress(
    prophoto: [f32; 3],
    white_knee: f64,
    chroma_knee: f64,
    combine: impl FnOnce(f64, f64) -> f64,
) -> Result<Mapped> {
    let [r, g, b] = WIDE.to_linear_srgb(prophoto).map(f64::from);
    if ![r, g, b].iter().all(|v| v.is_finite()) {
        return Err(CoreError::Decode("Non-finite wide-gamut color".into()));
    }
    let [wr, _, wb] = color::SRGB_TO_XYZ_D65[1].map(f64::from);
    let y = g + wr * (r - g) + wb * (b - g);
    if y <= 0.0 {
        return Ok(Mapped {
            linear_srgb: [0.0; 3],
            rolled_off: false,
            compressed: false,
            mapped_to_black: prophoto != [0.0; 3],
        });
    }
    // Keep a positive distance from white even for very large finite inputs.
    let target = shoulder(y, white_knee).min(1.0 - f64::from(f32::EPSILON));
    let delta = [r, g, b].map(|v| (v - y) * (target / y));
    // Relative distances to the black and white faces. One is the boundary.
    let dark = -delta.into_iter().fold(0.0, f64::min) / target;
    let bright = delta.into_iter().fold(0.0, f64::max) / (1.0 - target);
    let extent = combine(dark, bright);
    let scale = if extent > chroma_knee {
        shoulder(extent, chroma_knee).min(1.0 - f64::from(f32::EPSILON)) / extent
    } else {
        1.0
    };
    Ok(Mapped {
        linear_srgb: delta.map(|v| (target + v * scale) as f32),
        rolled_off: y > white_knee,
        compressed: extent > chroma_knee,
        mapped_to_black: false,
    })
}

/// Inspect signed, unbounded samples after the trial's tone and color edits.
pub struct Pipeline<'a> {
    base: DisplayPipeline<'a>,
    scene: Option<scene_mapping::Mapping<'a>>,
    camera_to_wide: [[f32; 3]; 3],
    srgb_to_wide: [[f32; 3]; 3],
    y_weights: [f32; 3],
}

impl<'a> Pipeline<'a> {
    /// Prepare once per render. None means cancellation.
    pub fn prepare(
        cpu: &'a CpuRenderer,
        head: &'a WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Self>> {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        if !settings.masks.is_empty()
            || !settings.color_grade.is_identity()
            || matches!(settings.profile, Profile::Dcp(_))
            || settings.uses_float_sharpen()
            || settings.uses_spatial_dehaze()
        {
            return Err(CoreError::Decode(
                "Wide-gamut trial does not support masks, color grading, DCP, precision sharpening or adaptive dehaze".into(),
            ));
        }
        if !head.matches_demosaic(raw, settings) {
            return Err(CoreError::Decode(
                "Wide-gamut trial requires a matching demosaic head".into(),
            ));
        }
        let base = DisplayPipeline::new(raw, settings, cpu)?;
        let Some(scene) =
            scene_mapping::Mapping::prepare(head, raw, settings, base.short_gains, None, cancel)
        else {
            return Ok(None);
        };
        let t = WIDE.to_linear_srgb_matrix();
        let inverse = color::invert3(&t).expect("fixed ProPhoto primaries");
        // C maps camera to sRGB, M is the fitted look in sRGB. Precompose
        // (T⁻¹ M T)(T⁻¹ C) = T⁻¹ (M C). No intermediate gamut mapping.
        let camera_to_wide = if base.working_space == WIDE {
            base.cam2rgb
        } else {
            color::mat3_mul(&inverse, &base.cam2rgb)
        };
        let y_weights = color::mat3_mul(&color::SRGB_TO_XYZ_D65, &t)[1];
        Ok(Some(Self {
            base,
            scene,
            camera_to_wide,
            srgb_to_wide: inverse,
            y_weights,
        }))
    }

    /// Input is the denoised camera pixel at (x, y) in the prepared head.
    /// Output is linear ProPhoto D50, before the final display mapping.
    pub fn working_pixel(&self, x: usize, y: usize, camera: [f32; 3]) -> [f32; 3] {
        let scene = self.scene.as_ref();
        let camera = scene.map_or(camera, |s| s.apply(x, y, camera));
        let exposed =
            std::array::from_fn(|i| camera[i] * self.base.wb[i] * self.base.exposure_gain);
        let wide = color::mat3_apply(&self.camera_to_wide, exposed);
        let [r, g, b] = scene.map_or(wide, |s| s.protect(wide));
        let [wr, _, wb] = self.y_weights;
        let luminance = g + wr * (r - g) + wb * (b - g);
        if luminance <= 0.0 {
            return [r, g, b];
        }
        let tone = self.tone(luminance);
        let gain = self
            .base
            .color_adjust
            .as_ref()
            .map_or(1.0, |adjust| chroma_gain(adjust, [r, g, b], tone));
        // Stabilize chroma around lifted blacks. Preserve signed excursions
        // on either side of the neutral axis, even if they exceed unity.
        let scale = gain * ((tone + 1e-4) / (luminance + 1e-4));
        [r, g, b].map(|v| tone + (v - luminance) * scale)
    }

    fn tone(&self, mut y: f32) -> f32 {
        let [knee, softness] = self.base.shoulder;
        if softness > 0.0 && y > knee {
            y = knee + (y - knee) / (1.0 + softness * (y - knee));
        }
        let Some(lut) = &self.base.tone_lut else {
            return y;
        };
        // Only the scalar lookup uses the fitted display transfer function.
        // Extend at unit slope above diffuse white instead of losing stops.
        let z = color::srgb_gamma(y.min(1.0)) * (TONE_LUT_SIZE - 1) as f32;
        let i = (z as usize).min(TONE_LUT_SIZE - 2);
        let value = lut[i] + (lut[i + 1] - lut[i]) * (z - i as f32);
        color::srgb_linearize(value) + (y - 1.0).max(0.0)
    }
}

fn chroma_gain(c: &ColorAdjust, [r, g, b]: [f32; 3], tone: f32) -> f32 {
    let t = color::srgb_gamma(tone.min(1.0)) * 3.0;
    let i = (t as usize).min(2);
    let by_luma =
        c.chroma_by_luma[i] + (c.chroma_by_luma[i + 1] - c.chroma_by_luma[i]) * (t - i as f32);
    let vibrance = if c.vibrance_coeff != 0.0 {
        let peak = r.max(g).max(b);
        let saturation = ((peak - r.min(g).min(b)) / peak.max(1e-4)).clamp(0.0, 1.0);
        1.0 + c.vibrance_coeff * (1.0 - saturation).powf(c.vibrance_weight)
    } else {
        1.0
    };
    (c.chroma_gain * by_luma * vibrance * c.saturation_factor).max(0.0)
}

/// Compare a cached head with the normal renderer. Only LinearProPhoto opts
/// into the experiment. As with CpuRenderer::render_working, None means cancel.
pub fn render_working(
    cpu: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    space: WorkingSpace,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Trial>> {
    if space == WorkingSpace::LinearSrgb {
        return Ok(cpu
            .render_working_checked(head, raw, settings, cancel)?
            .map(|image| Trial {
                image,
                diagnostics: None,
            }));
    }
    render_trial(cpu, head, raw, settings, cancel, |pipe, x, y, camera| {
        compress_output(pipe.working_pixel(x, y, camera))
    })
}

fn render_trial(
    cpu: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: Option<&AtomicBool>,
    map: impl Fn(&Pipeline<'_>, usize, usize, [f32; 3]) -> Result<Mapped> + Sync,
) -> Result<Option<Trial>> {
    let Some(matched) = demosaic::matching(cpu, head, raw, settings, cancel) else {
        return Ok(None);
    };
    let head = matched.as_ref();
    let mut request = std::borrow::Cow::Borrowed(settings);
    if settings.ai_denoise.enabled {
        if settings.ai_denoise.amount <= 0. {
            request.to_mut().ai_denoise.enabled = false;
        } else if head.ai_plate.is_none() {
            return Err(CoreError::Decode(
                "AI denoise requires a full-resolution plate".into(),
            ));
        }
    }
    let settings = request.as_ref();
    let Some(pipeline) = Pipeline::prepare(cpu, head, raw, settings, cancel)? else {
        return Ok(None);
    };
    let Some(denoise) = ManualNr::prepare(head, raw, settings, &cpu.calibration, None, cancel)
    else {
        return Ok(None);
    };
    let (width, height) = (head.width, head.height);
    let mut rgba = vec![0_u8; width * height * 4];
    let diagnostics = rgba
        .par_chunks_mut(width * 4)
        .enumerate()
        .map(|(y, row)| -> Result<Diagnostics> {
            let mut stats = Diagnostics::default();
            if is_cancelled(cancel) {
                return Ok(stats);
            }
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let camera = match &denoise {
                    Some(pass) => denoised_camera_pixel(head, pass, x, y),
                    None => ai_camera_pixel(head, settings, x, y),
                };
                let mapped = map(&pipeline, x, y, camera)?;
                stats.rolled_off += usize::from(mapped.rolled_off);
                stats.compressed += usize::from(mapped.compressed);
                stats.mapped_to_black += usize::from(mapped.mapped_to_black);
                pixel[..3].copy_from_slice(
                    &mapped
                        .linear_srgb
                        .map(|v| (color::srgb_gamma(v) * 255.0 + 0.5) as u8),
                );
                pixel[3] = 255;
            }
            Ok(stats)
        })
        .try_reduce(Diagnostics::default, |a, b| {
            Ok(Diagnostics {
                rolled_off: a.rolled_off + b.rolled_off,
                compressed: a.compressed + b.compressed,
                mapped_to_black: a.mapped_to_black + b.mapped_to_black,
            })
        })?;
    if is_cancelled(cancel) {
        return Ok(None);
    }
    let mut image = RenderedImage {
        width,
        height,
        rgba,
    };
    if let Some(pass) = SharpenPass::for_render(settings, &cpu.calibration, head) {
        if pass.apply(&mut image, settings, cancel).is_none() {
            return Ok(None);
        }
    }
    Ok(Some(Trial {
        image: apply_geometry(image, raw.metadata.orientation, settings),
        diagnostics: Some(diagnostics),
    }))
}

#[cfg(test)]
#[path = "wide_tests.rs"]
mod tests;
