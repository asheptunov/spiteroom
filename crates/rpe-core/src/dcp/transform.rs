//! DNG chapter 6, three-channel mosaic cameras. Operates on a demosaiced
//! sensor sample after levels normalization and before white balance.
use super::{
    invalid, mapping::mix_matrix, CameraProfile, HsvTable, Matrix, PreparedProfile, Result,
};
use crate::color::{cct_to_xyz, invert3, mat3_apply, mat3_mul, WorkingSpace};
use crate::metadata::IDENTITY_COLOR_MATRIX as IDENTITY;

#[derive(Clone, Copy, Debug)]
pub enum CameraWhite {
    /// Relative camera response to the selected neutral, before white balance.
    Neutral([f32; 3]),
    /// CIE 1931 chromaticity of the selected white.
    Xy([f32; 2]),
}

/// Per-file characterization. See [`crate::raw::dcp_input`] for the file probe.
#[derive(Clone, Debug)]
pub struct CameraInput {
    pub unique_camera_model: String,
    pub white: CameraWhite,
    /// Rawler leaves the integer scale in a DNG SHORT neutral's reciprocals.
    short_gains: Option<[f32; 3]>,
    pub analog_balance: [f32; 3],
    pub calibration_signature: String,
    /// CameraCalibration1 and CameraCalibration2 in profile illuminant order.
    pub calibration: [Matrix; 2],
    pub baseline_exposure: Option<f32>,
}

impl CameraInput {
    /// Ordinary native RAWs have no DNG per-unit calibration tags.
    pub fn new(unique_camera_model: String, white: CameraWhite) -> Self {
        Self {
            unique_camera_model,
            white,
            short_gains: None,
            analog_balance: [1.; 3],
            calibration_signature: String::new(),
            calibration: [IDENTITY; 2],
            baseline_exposure: None,
        }
    }

    pub(crate) fn from_short_neutral(model: String, values: [u16; 3]) -> Result<Self> {
        let white = short_neutral(values)?;
        let mut input = Self::new(model, CameraWhite::Neutral(white));
        input.short_gains = Some(white.map(f32::recip));
        Ok(input)
    }

    /// As-shot RGB multipliers for DCP edits of a SHORT AsShotNeutral DNG.
    /// Other encodings use the original decoder gains.
    /// These remain the as-shot values even when choosing a custom white.
    pub fn short_neutral_gains(&self) -> Option<[f32; 3]> {
        self.short_gains
    }

    fn to_reference(&self, profile: &CameraProfile, weight: f32) -> Result<Matrix> {
        positive(self.analog_balance)?;
        let cc = if profile.calibration_signature.as_deref().unwrap_or_default()
            == self.calibration_signature
        {
            mix_matrix(self.calibration[0], self.calibration[1], weight)
        } else {
            IDENTITY
        };
        inverse(&mat3_mul(&diagonal(self.analog_balance), &cc))
    }
}

/// Prepared once per file, profile and selected white.
pub struct CameraTransform<'a> {
    /// Temperature used to interpolate the profile, in kelvin.
    pub temperature: f32,
    /// Camera neutral, scaled so the first saturated channel reaches one.
    pub neutral: [f32; 3],
    /// File BaselineExposure plus profile BaselineExposureOffset in EV.
    pub baseline_ev: f32,
    pub prepared: PreparedProfile<'a>,
    matrix: Matrix,
    gain: f32,
    look_range: LookRange,
    creative_look: Option<&'a HsvTable>,
    /// Replaces the highlight roll-off and the display curve after it.
    pub(crate) tone: Option<super::CameraTone>,
}

#[derive(Clone, Copy)]
enum LookRange {
    Sdr,
    Extended,
    BoundedCamera,
    Camera([f32; 2]),
}

impl CameraProfile {
    /// Convert the selected white to both camera and XYZ coordinates, then
    /// precompose calibration, white balance and linear ProPhoto conversion.
    pub fn transform(&self, input: &CameraInput) -> Result<CameraTransform<'_>> {
        if input.unique_camera_model.trim().is_empty()
            || !self.matches_camera(&input.unique_camera_model)
        {
            return Err(invalid("profile does not match the camera model"));
        }
        let temperature = match input.white {
            CameraWhite::Xy(xy) => cct(xyz(xy)?),
            CameraWhite::Neutral(v) => self.neutral_temperature(input, normalize(v)?)?,
        };
        let prepared = self.prepare(temperature)?;
        let reference = input.to_reference(self, prepared.secondary_weight)?;
        let neutral = normalize(match input.white {
            CameraWhite::Xy(xy) => mat3_apply(
                &inverse(&reference)?,
                mat3_apply(&prepared.color_matrix, xyz(xy)?),
            ),
            CameraWhite::Neutral(v) => v,
        })?;
        let to_d50 = match prepared.forward_matrix {
            Some(fm) => {
                // The reference neutral must be computed *after* undoing
                // analog balance and per-unit calibration. Neither of these
                // matrices generally commutes with diagonal white balance.
                let n = positive(mat3_apply(&reference, neutral))?;
                let balance = mat3_mul(&diagonal(n.map(f32::recip)), &reference);
                // Correct small rounding errors in the tabulated D50 white.
                let white = positive(mat3_apply(&fm, [1.; 3]))?;
                let correction = diagonal(ratio(d50(), white));
                mat3_mul(&mat3_mul(&correction, &fm), &balance)
            }
            None => {
                let xyz = mat3_mul(&inverse(&prepared.color_matrix)?, &reference);
                let source = positive(mat3_apply(&xyz, neutral))?;
                mat3_mul(&bradford(source)?, &xyz)
            }
        };
        let matrix = WorkingSpace::LinearProPhoto.forward_matrix(&to_d50);
        inverse(&matrix)?;
        let baseline_ev = input.baseline_exposure.unwrap_or_default()
            + self.baseline_exposure_offset.unwrap_or_default();
        let gain = baseline_ev.exp2();
        if !gain.is_finite() || gain <= 0. {
            return Err(invalid("invalid baseline exposure"));
        }
        Ok(CameraTransform {
            temperature,
            neutral,
            prepared,
            baseline_ev,
            matrix,
            gain,
            look_range: if self.tone_curve.is_some() {
                LookRange::Sdr
            } else {
                LookRange::BoundedCamera
            },
            creative_look: None,
            tone: None,
        })
    }

    fn neutral_temperature(&self, input: &CameraInput, neutral: [f32; 3]) -> Result<f32> {
        // Preserve every successful solve. With tinted whites the minimum
        // in uv can be flat enough for f32 distance noise to alternate
        // between two nearby temperatures. Only retry exhausted iterations,
        // never invalid matrices, nonpositive whites or unsupported inputs.
        for estimate in [cct, projected_cct] {
            let mut weight = self.weight(5000.)?;
            for _ in 0..32 {
                let a = self.primary.color_matrix;
                let cm = self
                    .secondary
                    .as_ref()
                    .map_or(a, |b| mix_matrix(a, b.color_matrix, weight));
                let reference = mat3_apply(&input.to_reference(self, weight)?, neutral);
                let white = positive(mat3_apply(&inverse(&cm)?, reference))?;
                let temperature = estimate(white);
                let next = self.weight(temperature)?;
                if (next - weight).abs() < 0.0001 {
                    return Ok(temperature);
                }
                // Damping avoids alternating between the two endpoints.
                weight = (next + weight) * 0.5;
            }
        }
        Err(invalid("white balance did not converge"))
    }
}

impl<'a> CameraTransform<'a> {
    /// Pre-WB linear camera RGB → linear ProPhoto RGB. Signed channels and
    /// extended highlights are retained. No exposure, HSV or curve is applied.
    pub fn linear_prophoto(&self, camera: [f32; 3]) -> [f32; 3] {
        mat3_apply(&self.matrix, camera)
    }

    /// Diagnostic SDR rendering of one demosaiced sensor pixel. Omitted
    /// tables and tone curves are identity. No editor base look is added.
    pub fn render_srgb(&self, camera: [f32; 3]) -> [f32; 3] {
        WorkingSpace::LinearProPhoto.encode_srgb(self.linear_with_gain(camera, 1.))
    }

    /// Configure this render only. Standalone diagnostics have no camera
    /// shoulder. A supplied tone curve always owns its SDR input range.
    pub(crate) fn configure_look(
        &mut self,
        extended: bool,
        bounded: bool,
        shoulder: Option<[f32; 2]>,
    ) {
        self.look_range = if !extended || self.prepared.has_tone_curve() {
            LookRange::Sdr
        } else {
            let range = if bounded {
                LookRange::BoundedCamera
            } else {
                LookRange::Extended
            };
            shoulder.map_or(range, |[knee, softness]| {
                // Keep the rational shoulder asymptote `knee + 1/softness <= 1`
                // so finite vignette-lifted highlights roll smoothly below 1.0
                // instead of hard-clipping before XMP look pullback curves (#649).
                let softness = if softness > 0.0 && knee < 1.0 {
                    softness.max((1.0 - knee).recip())
                } else {
                    softness
                };
                LookRange::Camera([knee, softness])
            })
        };
    }

    pub(crate) fn attach_creative_look(&mut self, table: &'a HsvTable) {
        self.creative_look = Some(table);
    }

    #[inline]
    pub(crate) fn encode_display(&self, rgb: [f32; 3]) -> [f32; 3] {
        if let Some(tone) = &self.tone {
            return tone.encode(rgb);
        }
        match self.look_range {
            LookRange::Camera(_) => crate::color::encode_camera_tone(rgb),
            _ => WorkingSpace::LinearProPhoto.encode_srgb(rgb),
        }
    }

    /// Scene light after the camera correction and exposure, before any look.
    #[inline]
    pub(crate) fn exposed(&self, camera: [f32; 3], exposure: f32) -> [f32; 3] {
        let rgb = self.linear_prophoto(camera);
        // Sample the SDR camera correction at the top plane in highlights.
        // Restore headroom before baseline EV, which can be negative.
        let peak = rgb.into_iter().fold(1., f32::max);
        let normalized = rgb.map(|v| v / peak);
        let corrected = match self.look_range {
            LookRange::BoundedCamera => self.prepared.bounded_camera(normalized, camera),
            _ => self.prepared.apply_hue_sat(normalized),
        };
        corrected.map(|v| v * peak * self.gain * exposure)
    }

    /// Apply additional linear user exposure after the camera correction.
    pub(crate) fn linear_with_gain(&self, camera: [f32; 3], exposure: f32) -> [f32; 3] {
        if let Some(tone) = &self.tone {
            let camera = super::camera_tone::unclip(camera, self.neutral);
            let exposed = self.exposed(camera, exposure);
            return tone.look(&self.prepared, self.creative_look, exposed, exposure);
        }
        let exposed = self.exposed(camera, exposure);
        let look = match self.look_range {
            LookRange::Sdr => self.prepared.apply_look(exposed),
            LookRange::Extended | LookRange::BoundedCamera => self.prepared.extended_look(exposed),
            LookRange::Camera(shoulder) => {
                // Match the look table's black boundary even when it is
                // absent or neutral. Otherwise a negative channel keeps
                // falling as the others roll off, turning magenta black.
                let rolled = crate::calibration::roll_highlights_prophoto(
                    exposed.map(|v| v.max(0.)),
                    shoulder,
                );
                self.prepared.extended_look(rolled)
            }
        };
        let look = match self.creative_look {
            Some(table) => match self.look_range {
                LookRange::Sdr => table.apply_sdr(look),
                LookRange::Extended | LookRange::BoundedCamera | LookRange::Camera(_) => {
                    table.apply_extended(look)
                }
            },
            None => look,
        };
        self.prepared.apply_tone(look)
    }
}

fn xyz([x, y]: [f32; 2]) -> Result<[f32; 3]> {
    positive([x, y, 1. - x - y])?;
    positive([x / y, 1., (1. - x - y) / y])
}

// Closest Planckian white in CIE 1960 uv. Only its temperature selects the
// illuminant blend. Never replace the actual (potentially tinted) neutral.
fn cct(white: [f32; 3]) -> f32 {
    let uv = |[x, y, z]: [f32; 3]| {
        let d = x + 15. * y + 3. * z;
        (4. * x / d, 6. * y / d)
    };
    let (u, v) = uv(white);
    let dist = |mired: f32| {
        let (a, b) = uv(cct_to_xyz(1e6 / mired, 0.));
        (u - a).powi(2) + (v - b).powi(2)
    };
    let (mut lo, mut hi) = (1e6 / 25000., 1e6 / 1667.);
    for _ in 0..26 {
        let s = (hi - lo) / 3.;
        if dist(lo + s) < dist(hi - s) {
            hi -= s;
        } else {
            lo += s;
        }
    }
    2e6 / (lo + hi)
}

// At the closest point on the Planckian locus the white offset is
// perpendicular to the tangent. Bisect its signed projection in CIE 1960
// uv, using the same +/-5 mired span as cct_to_xyz. This also bridges
// the small jump between polynomial pieces at 4000 K.
fn projected_cct(white: [f32; 3]) -> f32 {
    let uv = |xyz: [f32; 3]| {
        let [x, y, z] = xyz.map(f64::from);
        let d = x + 15. * y + 3. * z;
        (4. * x / d, 6. * y / d)
    };
    let (u, v) = uv(white);
    let locus = |mired: f64| uv(cct_to_xyz((1e6 / mired) as f32, 0.));
    let (mut lo, mut hi) = (1e6 / 25000., 1e6 / 1667.);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        let (x, y) = locus(mid);
        let (a, b) = locus(mid - 5.);
        let (c, d) = locus(mid + 5.);
        if (u - x) * (c - a) + (v - y) * (d - b) > 0. {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (2e6 / (lo + hi)) as f32
}

fn inverse(m: &Matrix) -> Result<Matrix> {
    invert3(m)
        .filter(|inv| inv.iter().flatten().all(|v| v.is_finite()))
        .ok_or_else(|| invalid("invalid camera transform"))
}

fn positive(v: [f32; 3]) -> Result<[f32; 3]> {
    if v.iter().all(|v| v.is_finite() && *v > 0.) {
        Ok(v)
    } else {
        Err(invalid("invalid camera white or balance"))
    }
}

pub(crate) fn short_neutral(values: [u16; 3]) -> Result<[f32; 3]> {
    normalize(values.map(f32::from))
}

fn normalize(v: [f32; 3]) -> Result<[f32; 3]> {
    let peak = positive(v)?.into_iter().fold(0., f32::max);
    positive(v.map(|x| x / peak))
}

fn diagonal([r, g, b]: [f32; 3]) -> Matrix {
    [[r, 0., 0.], [0., g, 0.], [0., 0., b]]
}

fn ratio(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] / b[i])
}

fn d50() -> [f32; 3] {
    mat3_apply(&WorkingSpace::LinearProPhoto.to_xyz_matrix(), [1.; 3])
}

fn bradford(source: [f32; 3]) -> Result<Matrix> {
    let b = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let scale = ratio(mat3_apply(&b, d50()), positive(mat3_apply(&b, source))?);
    Ok(mat3_mul(&inverse(&b)?, &mat3_mul(&diagonal(scale), &b)))
}
