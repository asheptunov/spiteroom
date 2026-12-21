//! V2 Linear edits in signed, scene-linear ProPhoto. Stay in this space
//! across all masks. Only range sampling and the final SDR tail see sRGB.
use super::*;

type Rgb = [f32; 3];

// The display mapper preserves D65 Y. Resolve its weights in ProPhoto
// once, including adaptation, to edit about the same neutral upstream.
const fn weight(i: usize) -> f32 {
    let [r, g, b] = color::SRGB_TO_XYZ_D65[1];
    let m = color::WorkingSpace::LinearProPhoto.to_linear_srgb_matrix();
    r * m[0][i] + g * m[1][i] + b * m[2][i]
}

fn luminance([r, g, b]: Rgb) -> f32 {
    const RED: f32 = weight(0);
    const BLUE: f32 = weight(2);
    g + RED * (r - g) + BLUE * (b - g)
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    if t >= 1. {
        b
    } else {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }
}

// Only luminance indexes the familiar slider LUT. Interpolate between
// knots, extend past diffuse white with unit slope and keep the entire
// signed opponent. A lifted black knot adds neutral light, not chroma.
fn tone(rgb: Rgb, lut: &[f32; TONE_LUT_SIZE]) -> Rgb {
    let y = luminance(rgb);
    let black = color::srgb_linearize(lut[0]);
    if y <= 0. {
        return rgb.map(|v| v + black);
    }
    let pos = color::srgb_gamma(y) * (TONE_LUT_SIZE - 1) as f32;
    let i = (pos as usize).min(TONE_LUT_SIZE - 2);
    let value = lut[i] + (lut[i + 1] - lut[i]) * (pos - i as f32);
    let target = color::srgb_linearize(value) + (y - 1.).max(0.);
    let scale = ((target - black).max(0.) + 1e-4) / (y + 1e-4);
    rgb.map(|v| target + scale * (v - y))
}

fn chroma(rgb: Rgb, c: &ColorAdjust) -> Rgb {
    let [r, g, b] = rgb;
    let peak = r.max(g).max(b);
    let low = r.min(g).min(b);
    // Sample saturation in the actual working primaries, before any
    // channel has been clamped to a display face.
    let vibrance = if c.vibrance_coeff == 0. {
        1.
    } else {
        let rest = 1. - ((peak - low) / peak.max(1e-4)).clamp(0., 1.);
        let weight = rest * (rest * rest + 0.015 * 0.015).powf((c.vibrance_weight - 1.) * 0.5);
        (1. + c.vibrance_coeff * weight).max(0.)
    };
    let gain = c.chroma_gain * c.saturation_factor * vibrance;
    let y = luminance(rgb);
    // For reductions, measure how far the darkest channel must travel
    // toward gray in a square-root response. Solve for the equivalent
    // linear gain without dividing by the neutral-to-channel distance.
    // The ratio sets the speed only. Actual channels stay unbounded.
    let gain = if gain < 1. {
        let depth = (low / y.max(1e-7)).clamp(0., 1.).sqrt();
        let t = 1. - gain;
        let travel = t + 0.6 * gain * t * t;
        (1. - travel) * (1. + travel * (1. - depth) / (1. + depth))
    } else {
        gain
    };
    rgb.map(|v| y + (v - y) * gain)
}

fn edit(
    mut rgb: Rgb,
    curve: Option<&[f32; TONE_LUT_SIZE]>,
    hue: Option<f32>,
    color: Option<&ColorAdjust>,
) -> Rgb {
    if let Some(lut) = curve {
        rgb = tone(rgb, lut);
    }
    if let Some(degrees) = hue {
        // The hue wheel preserves both extrema, even outside [0, 1].
        rgb = color::rotate_hue(rgb, degrees);
    }
    color.map_or(rgb, |c| chroma(rgb, c))
}

// A signed color can press against black and white at once. Taking the
// larger distance alone makes the dark component race through the sRGB
// toe when the bright face takes over. Ease that switch with the fourth
// norm, factoring out the peak to keep extreme finite inputs bounded.
fn sdr(rgb: Rgb) -> Rgb {
    let extent = |dark: f64, bright: f64| {
        let peak = dark.max(bright);
        // Below this bound the joint norm cannot reach the 0.85 knee.
        if peak <= 0.70 {
            return peak;
        }
        let ratio = dark.min(bright) / peak;
        peak * (1. + ratio.powi(4)).sqrt().sqrt()
    };
    // Leave room for overlapping faces before a saturated ray reaches white.
    wide::compress(rgb, 0.825, 0.85, extent).map_or([0.; 3], |mapped| {
        // Matrix row-sum roundoff must never tint fully desaturated pixels.
        if rgb[0] == rgb[1] && rgb[2] == rgb[1] {
            [color::srgb_gamma(mapped.linear_srgb[1]); 3]
        } else {
            mapped.linear_srgb.map(color::srgb_gamma)
        }
    })
}

impl LocalPass<'_> {
    fn wide_adjust(&self, mut rgb: Rgb) -> Rgb {
        if let Some(gains) = self.wb {
            let y = luminance(gains);
            rgb = std::array::from_fn(|i| rgb[i] * gains[i] / y);
        }
        edit(rgb, self.lut.as_deref(), self.hue, self.color.as_ref())
    }
}

impl DisplayPipeline<'_> {
    pub(super) fn wide_pixel(
        &self,
        working: &WorkingImage,
        (x, y): (usize, usize),
        camera: Rgb,
        scene: Option<&scene_mapping::Mapping>,
        haze: Option<haze::Sample<'_>>,
        locals: &[LocalPass<'_>],
    ) -> Rgb {
        let i = y * working.width + x;
        let coverage = |p: &LocalPass| p.coverage[i] * p.opacity;
        let mut gain = self.exposure_gain;
        // A Noise mask replaces camera samples, never earlier local colors.
        // Resolve overlapping denoise amounts once before any tone passes.
        let mut camera = camera;
        for p in locals {
            if let Some(noise) = &p.noise {
                let t = coverage(p);
                if t > 0. {
                    camera = blend(camera, denoised_camera_pixel(working, noise, x, y), t);
                }
            }
            if p.linear_exposure != 1. {
                let t = coverage(p);
                gain *= if t >= 1. {
                    p.linear_exposure
                } else {
                    1. + t * (p.linear_exposure - 1.)
                };
            }
        }

        let develop = |cam, scene: Option<&scene_mapping::Mapping>| {
            let cam = scene.map_or(cam, |s| s.apply(x, y, cam));
            let rgb = self.linear_rgb(cam);
            let rgb = haze.map_or(rgb, |h| h.linear(rgb)).map(|v| v * gain);
            let rgb = scene.map_or(rgb, |s| s.protect(rgb));
            edit(
                rgb,
                self.tone_lut.as_ref(),
                None,
                self.color_adjust.as_ref(),
            )
        };

        let global = develop(camera, scene);
        let mut rgb = global;
        for p in locals {
            let t = coverage(p);
            if t <= 0. {
                continue;
            }
            let local = if let Some(mapping) = &p.scene {
                let mapped = develop(camera, Some(mapping));
                // Retain preceding masks and avoid a subtract/add round
                // trip for a single full-coverage tone adjustment.
                std::array::from_fn(|j| mapped[j] + (rgb[j] - global[j]))
            } else {
                rgb
            };
            rgb = blend(rgb, p.wide_adjust(local), t);
        }

        // Grade and the visible Dehaze response are display operations.
        // Keep the existing float-sRGB contract through sharpening and ICC.
        let mut display = sdr(rgb);
        if let Some(grade) = &self.grade {
            display = grade.apply(display);
        }
        for p in locals {
            if let Some(grade) = &p.grade {
                display = blend(display, grade.apply(display), coverage(p));
            }
        }
        haze.map_or(display, |h| h.display(display))
    }
}

#[cfg(test)]
#[path = "linear_tests.rs"]
mod tests;
