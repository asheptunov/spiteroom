//! Bounded, opt-in ingestion of standalone RGB camera profiles (#295).
//! See docs/dcp.md. Reading does not install a profile or alter any renders.

mod binding;
mod camera_tone;
mod creative;
mod directory;
mod look_binding;
mod mapping;
mod natural_spline;
mod tone;
mod transform;

pub(crate) use binding::NormalizedWhite;
pub use binding::{ProfileId, ResolvedProfile};
pub(crate) use camera_tone::{black, sensor_black, sensor_offset, CameraTone, ToneFit};
pub use creative::CreativeLook;
pub use look_binding::{LookId, ResolvedLook};
pub use mapping::PreparedProfile;
pub(crate) use natural_spline::NaturalSpline;
pub(crate) use transform::short_neutral;
pub use transform::{CameraInput, CameraTransform, CameraWhite};

use std::io::Read;
use std::path::Path;

use directory::{Directory, Field};
use rawler::tags::DngTag as Tag;

use crate::{CoreError, Result};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_CELLS: usize = 262_144;

/// Matrix entries are in row-major order.
pub type Matrix = [[f32; 3]; 3];

/// One illuminant's color characterization, in file order.
#[derive(Debug, Clone)]
pub struct Calibration {
    /// EXIF LightSource code. Zero denotes an unspecified illuminant.
    pub illuminant: u16,
    /// XYZ to reference camera RGB.
    pub color_matrix: Matrix,
    /// White-balanced reference camera RGB to XYZ D50, when supplied.
    pub forward_matrix: Option<Matrix>,
    pub hue_sat_map: Option<HsvTable>,
}

/// Encoding of the value coordinate for table lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Linear,
    Srgb,
}

#[derive(Debug, Clone)]
pub struct HsvTable {
    /// Hue, saturation and value divisions, respectively.
    pub dimensions: [u32; 3],
    pub encoding: Encoding,
    /// [hue shift in degrees, saturation scale, value scale]. Saturation
    /// varies fastest, then hue, then value.
    pub cells: Vec<[f32; 3]>,
}

/// A standalone per-camera DCP. Optional tags remain distinguishable from
/// explicit identity adjustments. No implicit white balance or tone mapping.
#[derive(Debug, Clone)]
pub struct CameraProfile {
    pub unique_camera_model: String,
    pub name: String,
    pub copyright: Option<String>,
    pub calibration_signature: Option<String>,
    pub embed_policy: Option<u32>,
    pub primary: Calibration,
    pub secondary: Option<Calibration>,
    /// Separate from a RAW's BaselineExposure tag.
    pub baseline_exposure_offset: Option<f32>,
    pub look_table: Option<HsvTable>,
    /// Linear [input, output] knots, evaluated by the prepared profile.
    pub tone_curve: Option<Vec<[f32; 2]>>,
}

/// Rendering requirements detected before registering a standalone profile.
/// These affect new imports only. Keep the prior interpretation for saved IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportRequirements {
    pub hdr: bool,
    pub gain_map: bool,
}

impl CameraProfile {
    /// Read one explicitly selected profile, capped even if the file grows.
    pub fn read(path: &Path) -> Result<Self> {
        Self::parse(&Self::read_bytes(path)?)
    }

    /// Read one snapshot for hashing, validation and local registration.
    pub fn read_bytes(path: &Path) -> Result<Vec<u8>> {
        let file = std::fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("expected a regular file"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid("profile exceeds 16 MiB"));
        }
        Ok(bytes)
    }

    /// Case-insensitive ASCII comparison against the complete DNG model ID.
    /// A bare camera model or a matching filename is insufficient.
    pub fn matches_camera(&self, unique_camera_model: &str) -> bool {
        self.unique_camera_model
            .trim()
            .eq_ignore_ascii_case(unique_camera_model.trim())
    }

    /// Probe the same bytes used for parsing. Saved edits may already depend
    /// on an older interpretation, so ordinary parsing remains replay-compatible.
    pub fn import_requirements(bytes: &[u8]) -> Result<ImportRequirements> {
        let dir = Directory::parse(bytes)?;
        Ok(ImportRequirements {
            hdr: dir.requires_hdr()?,
            gain_map: dir.has_gain_map(),
        })
    }

    /// Read only the HDR requirement from the import checks.
    pub fn requires_hdr(bytes: &[u8]) -> Result<bool> {
        Ok(Self::import_requirements(bytes)?.hdr)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let dir = Directory::parse(bytes)?;
        if [
            Tag::CalibrationIlluminant3,
            Tag::ColorMatrix3,
            Tag::ForwardMatrix3,
            Tag::ProfileHueSatMapData3,
            Tag::IlluminantData1,
            Tag::IlluminantData2,
            Tag::IlluminantData3,
        ]
        .iter()
        .any(|&tag| dir.get(tag).is_some())
        {
            return Err(invalid("third or custom illuminant unsupported"));
        }
        let name = required_text(&dir, Tag::ProfileName)?;
        let unique_camera_model = required_text(&dir, Tag::UniqueCameraModel)?;
        let primary = calibration(&dir, false)?;
        let secondary = if [
            Tag::CalibrationIlluminant2,
            Tag::ColorMatrix2,
            Tag::ForwardMatrix2,
            Tag::ProfileHueSatMapData2,
        ]
        .iter()
        .any(|&tag| dir.get(tag).is_some())
        {
            let second = calibration(&dir, true)?;
            if primary.illuminant == 0
                || second.illuminant == 0
                || primary.illuminant == second.illuminant
            {
                return Err(invalid("expected distinct known dual illuminants"));
            }
            if second.hue_sat_map.is_some() && primary.hue_sat_map.is_none() {
                return Err(invalid("second hue/saturation map without first"));
            }
            Some(second)
        } else {
            None
        };
        let tone_curve = dir.get(Tag::ProfileToneCurve).map(curve).transpose()?;
        let baseline_exposure_offset = dir
            .get(Tag::BaselineExposureOffset)
            .map(Field::rationals::<1>)
            .transpose()?
            .map(|[ev]| ev);
        Ok(Self {
            unique_camera_model,
            name,
            copyright: dir.text(Tag::ProfileCopyright)?,
            calibration_signature: dir.text(Tag::ProfileCalibrationSignature)?,
            embed_policy: dir.long(Tag::ProfileEmbedPolicy)?,
            primary,
            secondary,
            baseline_exposure_offset,
            look_table: table(&dir, Tag::ProfileLookTableData)?,
            tone_curve,
        })
    }
}

fn invalid(reason: &str) -> CoreError {
    CoreError::Decode(format!("DCP: {reason}"))
}

fn required_text(dir: &Directory<'_>, tag: Tag) -> Result<String> {
    dir.text(tag)?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid(&format!("missing or blank {tag:?}")))
}

fn calibration(dir: &Directory<'_>, second: bool) -> Result<Calibration> {
    let (illuminant, color, forward, data) = if second {
        (
            Tag::CalibrationIlluminant2,
            Tag::ColorMatrix2,
            Tag::ForwardMatrix2,
            Tag::ProfileHueSatMapData2,
        )
    } else {
        (
            Tag::CalibrationIlluminant1,
            Tag::ColorMatrix1,
            Tag::ForwardMatrix1,
            Tag::ProfileHueSatMapData1,
        )
    };
    let illuminant = dir
        .get(illuminant)
        .map(Field::short)
        .transpose()?
        .unwrap_or(0);
    Ok(Calibration {
        illuminant,
        color_matrix: matrix(dir.require(color)?)?,
        forward_matrix: dir.get(forward).map(matrix).transpose()?,
        hue_sat_map: table(dir, data)?,
    })
}

fn matrix(field: &Field<'_>) -> Result<Matrix> {
    let [a, b, c, d, e, f, g, h, i] = field.rationals::<9>()?;
    let m = [[a, b, c], [d, e, f], [g, h, i]];
    crate::color::invert3(&m).ok_or_else(|| invalid("singular matrix"))?;
    Ok(m)
}

fn curve(field: &Field<'_>) -> Result<Vec<[f32; 2]>> {
    let points = field.floats::<2>(2..=65_536)?;
    validate_curve(&points)?;
    Ok(points)
}

fn validate_curve(points: &[[f32; 2]]) -> Result<()> {
    if !(2..=65_536).contains(&points.len())
        || points.first() != Some(&[0., 0.])
        || points.last() != Some(&[1., 1.])
        || points.windows(2).any(|pair| pair[0][0] >= pair[1][0])
        || points.iter().flatten().any(|x| !(0.0..=1.0).contains(x))
    {
        return Err(invalid("invalid tone curve"));
    }
    Ok(())
}

fn table(dir: &Directory<'_>, data: Tag) -> Result<Option<HsvTable>> {
    let (dims, encoding) = if matches!(data, Tag::ProfileLookTableData) {
        (Tag::ProfileLookTableDims, Tag::ProfileLookTableEncoding)
    } else {
        (Tag::ProfileHueSatMapDims, Tag::ProfileHueSatMapEncoding)
    };
    let Some(field) = dir.get(data) else {
        if dir.get(dims).is_some() && !matches!(data, Tag::ProfileHueSatMapData2) {
            return Err(invalid("table dimensions without data"));
        }
        return Ok(None);
    };
    let dimensions = dir.require(dims)?.longs::<3>()?;
    let count = cell_count(dimensions)?;
    let encoding = match dir.long(encoding)?.unwrap_or(0) {
        0 => Encoding::Linear,
        1 => Encoding::Srgb,
        _ => return Err(invalid("unknown table encoding")),
    };
    let cells = field.floats::<3>(count..=count)?;
    let table = HsvTable {
        dimensions,
        encoding,
        cells,
    };
    table.validate()?;
    Ok(Some(table))
}

fn cell_count(dimensions: [u32; 3]) -> Result<usize> {
    let [h, s, v] = dimensions.map(|d| d as usize);
    h.checked_mul(s)
        .and_then(|n| n.checked_mul(v))
        .filter(|&n| n > 0 && n <= MAX_CELLS && s >= 2)
        .ok_or_else(|| invalid("invalid table dimensions"))
}

impl HsvTable {
    fn validate(&self) -> Result<()> {
        let count = cell_count(self.dimensions)?;
        let s = self.dimensions[1] as usize;
        if self.cells.len() != count
            || self.cells.iter().enumerate().any(|(i, c)| {
                !c.iter().all(|x| x.is_finite())
                    || c[1] < 0.
                    || c[2] < 0.
                    || (i % s == 0 && c[2] != 1.)
            })
        {
            return Err(invalid("invalid HSV table cells"));
        }
        Ok(())
    }
}
