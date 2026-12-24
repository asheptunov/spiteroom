//! DNG chapter 6, normalized linear ProPhoto inputs. Prepare once per WB.
//! Keep the camera map, creative look and tone separate for pipeline ordering.
use crate::render::smoothstep;
use std::borrow::Cow;

use super::{invalid, tone::Tone, CameraProfile, Encoding, HsvTable, Matrix, Result};
use crate::color::{hsv_to_rgb, invert3, srgb_gamma, srgb_linearize};

/// A camera profile evaluated at one white balance. No camera-neutral,
/// exposure, white balance or display transform is implicitly applied.
pub struct PreparedProfile<'a> {
    /// 0 at the first calibration and 1 at the second, in file order.
    pub secondary_weight: f32,
    /// XYZ → reference camera RGB under the chosen illuminant.
    pub color_matrix: Matrix,
    /// Balanced reference camera RGB → XYZ D50.
    pub forward_matrix: Option<Matrix>,
    camera: Option<Cow<'a, HsvTable>>,
    shadow_weight: f32,
    look: Option<&'a HsvTable>,
    extended_look: Option<&'a HsvTable>,
    tone: Option<Tone<'a>>,
}

impl CameraProfile {
    // Neutral inversion needs just the weight, without allocating a table
    // or solving a spline on each iteration.
    pub(super) fn weight(&self, temperature_kelvin: f32) -> Result<f32> {
        if !temperature_kelvin.is_finite() || temperature_kelvin <= 0.0 {
            return Err(invalid("expected a positive finite color temperature"));
        }
        let Some(second) = &self.secondary else {
            return Ok(0.);
        };
        let a = kelvin(self.primary.illuminant)?.recip();
        let b = kelvin(second.illuminant)?.recip();
        if a == b {
            return Err(invalid("indistinguishable illuminant temperatures"));
        }
        Ok(((temperature_kelvin.recip() - a) / (b - a)).clamp(0., 1.))
    }

    /// Interpolate in reciprocal temperature, clamping outside the endpoints.
    /// Input is correlated color temperature in kelvin, independent of UI labels.
    pub fn prepare(&self, temperature_kelvin: f32) -> Result<PreparedProfile<'_>> {
        let first = &self.primary;
        let weight = self.weight(temperature_kelvin)?;
        let mut color_matrix = first.color_matrix;
        let mut forward_matrix = first.forward_matrix;
        let mut camera = first.hue_sat_map.as_ref().map(Cow::Borrowed);
        if let Some(table) = &camera {
            table.validate()?;
        }
        if let Some(second) = &self.secondary {
            color_matrix = mix_matrix(first.color_matrix, second.color_matrix, weight);
            forward_matrix = match (first.forward_matrix, second.forward_matrix) {
                (Some(a), Some(b)) => Some(mix_matrix(a, b, weight)),
                (None, None) => None,
                _ => return Err(invalid("incomplete pair of forward matrices")),
            };
            // A single primary map applies at every temperature.
            if let Some(b) = &second.hue_sat_map {
                let a = first
                    .hue_sat_map
                    .as_ref()
                    .ok_or_else(|| invalid("missing first HSV table"))?;
                b.validate()?;
                if a.dimensions != b.dimensions || a.encoding != b.encoding {
                    return Err(invalid("incompatible illuminant tables"));
                }
                camera = Some(if weight == 0. {
                    Cow::Borrowed(a)
                } else if weight == 1. {
                    Cow::Borrowed(b)
                } else {
                    Cow::Owned(HsvTable {
                        dimensions: a.dimensions,
                        encoding: a.encoding,
                        cells: a
                            .cells
                            .iter()
                            .zip(&b.cells)
                            .map(|(&x, &y)| mix(x, y, weight))
                            .collect(),
                    })
                });
            }
        }
        for m in std::iter::once(&color_matrix).chain(forward_matrix.as_ref()) {
            if !m.iter().flatten().all(|v| v.is_finite()) || invert3(m).is_none() {
                return Err(invalid("invalid interpolated matrix"));
            }
        }
        let look = self.look_table.as_ref();
        if let Some(table) = look {
            table.validate()?;
        }
        Ok(PreparedProfile {
            secondary_weight: weight,
            color_matrix,
            forward_matrix,
            shadow_weight: camera.as_deref().map_or(1., HsvTable::shadow_weight),
            camera,
            look,
            // An identity look must also be transparent for signed RGB.
            // Earlier recipes still pass through the bounded HSV conversion.
            extended_look: look
                .filter(|table| table.cells.iter().any(|cell| *cell != [0., 1., 1.])),
            tone: self.tone_curve.as_deref().map(Tone::new).transpose()?,
        })
    }
}

// Nominal CCTs for standard illuminants. Do not infer a CCT for unknown
// or custom spectra. A single-illuminant profile needs no temperature lookup.
fn kelvin(code: u16) -> Result<f32> {
    Ok(match code {
        17 => 2856.,
        18 => 4874.,
        19 => 6774.,
        20 => 5503.,
        21 => 6504.,
        22 => 7504.,
        23 => 5003.,
        24 => 3200.,
        _ => return Err(invalid("unsupported dual illuminant")),
    })
}

pub(super) fn mix_matrix(a: Matrix, b: Matrix, t: f32) -> Matrix {
    std::array::from_fn(|i| mix(a[i], b[i], t))
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] * (1. - t) + b[i] * t)
}

impl PreparedProfile<'_> {
    pub(crate) fn has_tone_curve(&self) -> bool {
        self.tone.is_some()
    }

    /// Camera correction before the exposure and creative stages.
    pub fn apply_hue_sat(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.camera.as_ref().map_or(rgb, |map| map.apply(rgb))
    }

    /// Match the HSV floor even for an absent camera map. A negative
    /// channel after the matrix need not be a negative sensor sample.
    /// Preserve the latter's cancellation near black to avoid amplifying
    /// color noise. Keep genuine camera corrections at their own floor.
    #[inline]
    pub(super) fn bounded_camera(&self, rgb: [f32; 3], sensor: [f32; 3]) -> [f32; 3] {
        let corrected = self.apply_hue_sat(rgb);
        if self.shadow_weight == 0. || rgb.into_iter().all(|x| x >= 0.) {
            return corrected;
        }
        let [r, g, b] = sensor;
        let peak = r.max(g).max(b).max(0.);
        // Retain a signed residual once the undershoot reaches 5% of
        // the peak. Fade it out over 2 to 7% of sensor white, before EV,
        // so strong saturated colors never collapse to black.
        let noise = smoothstep(0., 0.05 * peak.max(1e-6), -r.min(g).min(b))
            * (1. - smoothstep(0.02, 0.07, peak));
        let retain = self.shadow_weight * noise;
        std::array::from_fn(|i| corrected[i].max(0.) + retain * rgb[i].min(0.))
    }

    /// Apply the independent look table after exposure and before tone mapping.
    pub fn apply_look(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.look.map_or(rgb, |map| map.apply(rgb))
    }

    /// The last value plane defines the look beyond diffuse white. Scale
    /// all components together for lookup to retain hue and saturation,
    /// then restore the scale before display mapping.
    pub(super) fn extended_look(&self, rgb: [f32; 3]) -> [f32; 3] {
        let Some(table) = self.extended_look else {
            return rgb;
        };
        let peak = rgb.into_iter().fold(1., f32::max);
        if peak == 1. {
            return table.apply(rgb);
        }
        table.apply(rgb.map(|v| v / peak)).map(|v| v * peak)
    }

    /// Map the extreme channels and preserve the middle channel's position.
    pub fn apply_tone(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.tone.as_ref().map_or(rgb, |tone| tone.apply(rgb))
    }
}

impl HsvTable {
    pub(super) fn apply_sdr(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.apply(rgb)
    }

    pub(super) fn apply_extended(&self, rgb: [f32; 3]) -> [f32; 3] {
        let peak = rgb.into_iter().fold(1., f32::max);
        if peak == 1. {
            return self.apply(rgb);
        }
        self.apply(rgb.map(|v| v / peak)).map(|v| v * peak)
    }

    // Calculate once after interpolating the illuminants. A tiny change
    // to one entry must not flip the black response of the entire table.
    // Express hue in sectors so it has the same unit interval as S and V.
    fn shadow_weight(&self) -> f32 {
        let mut change = 0_f32;
        for &[h, s, v] in &self.cells {
            change = change
                .max(h.abs() / 60.)
                .max((s - 1.).abs())
                .max((v - 1.).abs());
            if change >= 0.01 {
                return 0.;
            }
        }
        1. - smoothstep(0., 0.01, change)
    }

    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        if !rgb.iter().all(|v| v.is_finite()) {
            return [0.; 3];
        }
        let [r, g, b] = rgb.map(|v| v.clamp(0., 1.));
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        // Valid profiles preserve grays at every value and hue.
        if delta == 0. {
            return [max; 3];
        }
        let hue = 60.
            * if r == max {
                // |g - b| <= delta, so only negative sectors need wrapping.
                let sector = (g - b) / delta;
                if sector < 0. {
                    sector + 6.
                } else {
                    sector
                }
            } else if g == max {
                (b - r) / delta + 2.
            } else {
                (r - g) / delta + 4.
            };
        let sat = delta / max;
        // Only V is encoded, and only for a 3D table. Its scale operates in
        // that same domain, before converting the result back to linear.
        let encoded = self.dimensions[2] > 1 && self.encoding == Encoding::Srgb;
        let value = if encoded { srgb_gamma(max) } else { max };
        let [shift, scale, gain] = self.lookup(hue, sat, value);
        let adjusted = (value * gain).clamp(0., 1.);
        let output = if encoded {
            srgb_linearize(adjusted)
        } else {
            adjusted
        };
        hsv_to_rgb(hue + shift, sat * scale, output)
    }

    /// The prepared state has validated dimensions and matching cell counts.
    fn lookup(&self, hue: f32, sat: f32, value: f32) -> [f32; 3] {
        let [h, s, v] = self.dimensions.map(|n| n as usize);
        let hf = hue / 360. * h as f32;
        let sf = sat * (s - 1) as f32;
        let vf = value * (v - 1) as f32;
        let hi = hf as usize % h;
        let si = sf as usize;
        let vi = vf as usize;
        let plane = |z: usize| {
            let row = |y: usize| {
                let base = (z * h + y) * s;
                mix(
                    self.cells[base + si],
                    self.cells[base + (si + 1).min(s - 1)],
                    sf.fract(),
                )
            };
            mix(row(hi), row((hi + 1) % h), hf.fract())
        };
        if v == 1 || vi == v - 1 {
            plane(vi)
        } else {
            mix(plane(vi), plane(vi + 1), vf.fract())
        }
    }
}
