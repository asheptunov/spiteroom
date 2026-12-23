//! An alternative to the scalar tone experiment. Keep the fitted Camera
//! response in its own coordinates. Move only user chroma into linear ProPhoto.

use super::*;

/// Explicit, per-call V2 Camera diagnostic. No saved setting selects it.
/// Other profiles, masks, color grading, Precision sharpening and spatial
/// Dehaze are unsupported. AI denoise needs a matching full-resolution plate.
/// As for [render_working], cancellation returns `Ok(None)`.
pub fn render_camera_working(
    cpu: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Trial>> {
    if is_cancelled(cancel) {
        return Ok(None);
    }
    if settings.process_version != ProcessVersion::V2
        || settings.profile != Profile::Camera
        || settings.dcp_camera_tone
    {
        return Err(CoreError::Decode(
            "The calibrated wide-gamut trial requires V2 Camera without DCP settings".into(),
        ));
    }
    render_trial(cpu, head, raw, settings, cancel, |pipe, x, y, camera| {
        let scene = pipe.scene.as_ref();
        let camera = scene.map_or(camera, |s| s.apply(x, y, camera));
        let rgb = pipe.base.linear_rgb(camera);
        pipe.map_camera_look(rgb)
    })
}

// Smoothly combine the pressure on opposite faces. The maximum alone
// has a sharp cusp when the limiting channel switches from black to white.
// Factoring out the larger pressure keeps the sixteenth power bounded.
fn joint_extent(a: f64, b: f64) -> f64 {
    let peak = a.max(b);
    if peak == 0. {
        return 0.;
    }
    peak * (1. + (a.min(b) / peak).powi(16))
        .sqrt()
        .sqrt()
        .sqrt()
        .sqrt()
}

// Continue the transfer instead of clamping signed and over-white channels.
// The slope at encoded white is approximately 1 / 2.275 in linear input.
fn channel(v: f32, lut: Option<&[f32; TONE_LUT_SIZE]>) -> f32 {
    let encoded = color::srgb_gamma(v.abs());
    let tone = lut.map_or(encoded, |curve| {
        let z = encoded * (TONE_LUT_SIZE - 1) as f32;
        let i = (z as usize).min(TONE_LUT_SIZE - 2);
        curve[i] + (curve[i + 1] - curve[i]) * (z - i as f32)
    });
    let value = tone + (v.abs() - 1.).max(0.) / 2.275;
    if v < 0. {
        // Unbounded negative extrapolation can darken saturated highlights
        // as exposure increases. Retain a short signed continuation.
        const TOE: f32 = 0.035;
        // Dehaze and lifted blacks can move the first knot off zero.
        let black = lut.map_or(0., |curve| curve[0]);
        let difference = (value - black).max(0.);
        black - TOE * (difference / (TOE + difference))
    } else {
        value
    }
}

fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn chroma(c: &ColorAdjust, rgb: [f32; 3]) -> ([f32; 3], f32) {
    let [r, g, b] = rgb;
    let y = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0., 1.);
    let t = (y * 3.).min(2.999);
    let i = t as usize;
    let gains = c.chroma_by_luma;
    let base = c.chroma_gain * (gains[i] + (gains[i + 1] - gains[i]) * (t - i as f32));
    let calibrated = rgb.map(|v| y + base * (v - y));
    let vibrance = if c.vibrance_coeff == 0. {
        1.
    } else {
        let peak = r.max(g).max(b);
        let sat = ((peak - r.min(g).min(b)) / peak.max(1e-4)).clamp(0., 1.);
        let rest = 1. - sat;
        // Smooth Vibrance already limits the slope at full saturation.
        // Keep the signed trial's original continuation for older edits.
        let weight = if c.vibrance_knee.is_some() {
            c.vibrance_response(rest)
        } else {
            rest * rest.max(0.008).powf(c.vibrance_weight - 1.)
        };
        (1. + c.vibrance_coeff * weight).max(0.)
    };
    (calibrated, c.saturation_factor * vibrance)
}

impl Pipeline<'_> {
    fn map_camera_look(&self, rgb: [f32; 3]) -> Result<Mapped> {
        if !rgb.into_iter().all(f32::is_finite) {
            return Err(CoreError::Decode("Non-finite Camera color".into()));
        }
        let [knee, soft] = self.base.shoulder;
        let rolled = rgb.map(|v| {
            if soft > 0. && v > knee {
                knee + (v - knee) / (1. + soft * (v - knee))
            } else {
                v
            }
        });
        let protected = self.scene.as_ref().map_or(rolled, |s| s.protect(rolled));
        let display = protected.map(|v| channel(v, self.base.tone_lut.as_ref()));
        let (calibrated, user_gain) = self
            .base
            .color_adjust
            .as_ref()
            .map_or((display, 1.), |c| chroma(c, display));
        let rgb = calibrated.map(linear);
        let [wr, _, wb] = color::SRGB_TO_XYZ_D65[1];
        let [r, g, b] = rgb;
        let y = g + wr * (r - g) + wb * (b - g);
        // Both linear spaces share the neutral axis. Transform only chroma
        // so a strong edit cannot amplify roundoff in the matrix row sums.
        let opponent = color::mat3_apply(&self.srgb_to_wide, rgb.map(|v| v - y));
        let edited = opponent.map(|v| y + v * user_gain);
        compress(edited, 0.98, 0.98, joint_extent)
    }
}

#[cfg(test)]
#[path = "camera_tests.rs"]
mod tests;
