//! Non-destructive edit model. [`DevelopSettings`] is a pure, serializable
//! description of adjustments. It never touches pixels itself — the render
//! pipeline interprets it. Every field defaults to an identity (no-op) value —
//! except [`Sharpen`], whose default is Lightroom's capture sharpening — so a
//! freshly imported photo has `DevelopSettings::default()` applied.

use serde::{Deserialize, Serialize};

use crate::metadata::Orientation;

/// Current schema version, bumped when the serialized shape changes so old
/// catalogs can be migrated.
pub const DEVELOP_SCHEMA_VERSION: u32 = 1;

/// Lightroom-compatible default Color noise-reduction amount. A named serde
/// default keeps catalogs written before #227 compatible without a schema
/// migration.
fn default_color_nr() -> f32 {
    25.0
}

/// White balance treatment.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WhiteBalance {
    /// Use the camera's as-shot multipliers (the default).
    #[default]
    AsShot,
    /// Explicit color temperature (Kelvin) and tint (green/magenta, -150..150).
    Custom { temperature: f32, tint: f32 },
}

/// Neutral daylight seed for a Custom white balance derived from As-shot — used
/// when one axis is set while the other is unspecified (matches editors that
/// seed Custom from a sensible default rather than from nothing).
pub const CUSTOM_WB_SEED: (f32, f32) = (5500.0, 0.0);

impl WhiteBalance {
    /// This WB as `(temperature, tint)`, seeding from [`CUSTOM_WB_SEED`] when
    /// currently As-shot.
    pub fn custom_components(self) -> (f32, f32) {
        match self {
            WhiteBalance::Custom { temperature, tint } => (temperature, tint),
            WhiteBalance::AsShot => CUSTOM_WB_SEED,
        }
    }

    /// Switch to Custom with the temperature replaced (tint preserved/seeded).
    pub fn with_temperature(self, temperature: f32) -> WhiteBalance {
        let (_, tint) = self.custom_components();
        WhiteBalance::Custom { temperature, tint }
    }

    /// Switch to Custom with the tint replaced (temperature preserved/seeded).
    pub fn with_tint(self, tint: f32) -> WhiteBalance {
        let (temperature, _) = self.custom_components();
        WhiteBalance::Custom { temperature, tint }
    }
}

/// The base render profile — the "look" every other adjustment sits on top of
/// (Lightroom's Profile picker). Real per-camera profiles (DCP / look tables,
/// #18) become further entries here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// The camera-matched base look: baseline exposure + base tone curve.
    #[default]
    Camera,
    /// Black & white: the camera base look with a fitted channel-mixer
    /// grayscale conversion (Lightroom's Adobe Monochrome analogue).
    Monochrome,
    /// No base look — the bare scene-linear→sRGB render. A flat starting
    /// point, and an honest view of the sensor data.
    Linear,
}

impl Profile {
    /// Every profile, in display order — drives the GUI dropdown and the parse
    /// error hint, so new entries are automatically listed everywhere.
    pub const ALL: [Profile; 3] = [Profile::Camera, Profile::Monochrome, Profile::Linear];

    /// Canonical lowercase name: the serde wire form (must match
    /// `rename_all = "snake_case"` above) and the CLI parse/print form.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Camera => "camera",
            Profile::Monochrome => "monochrome",
            Profile::Linear => "linear",
        }
    }
}

impl std::str::FromStr for Profile {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        Profile::ALL
            .into_iter()
            .find(|p| p.name() == s)
            .ok_or_else(|| {
                let names: Vec<_> = Profile::ALL.iter().map(|p| p.name()).collect();
                format!("unknown profile '{s}' (use {})", names.join("|"))
            })
    }
}

impl std::fmt::Display for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Detail-panel sharpening (Lightroom's Detail panel). `radius` is in
/// **full-resolution pixels**: renders at reduced resolution scale it down, so
/// a fit-view preview shows sharpening subtly while 1:1 shows the full effect
/// (as Lightroom does).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sharpen {
    /// Overall strength, 0..=150; 0 disables the pass entirely.
    pub amount: f32,
    /// Unsharp-mask radius (Gaussian sigma), 0.5..=3.0 full-res pixels.
    pub radius: f32,
    /// High-frequency emphasis, 0..=100: low compresses strong edges (halo
    /// suppression), high boosts fine texture toward the raw high-pass.
    pub detail: f32,
    /// Edge-mask threshold, 0..=100: 0 sharpens everywhere; higher restricts
    /// sharpening to increasingly strong edges.
    pub masking: f32,
}

impl Default for Sharpen {
    /// Lightroom's raw-file Detail defaults (amount 40, radius 1.0, detail 25,
    /// masking 0) — the capture sharpening every raw receives by default.
    fn default() -> Self {
        Sharpen {
            amount: 40.0,
            radius: 1.0,
            detail: 25.0,
            masking: 0.0,
        }
    }
}

/// Lightroom-style machine-learning denoise controls. The model result is
/// cached separately from these settings; changing `amount` only re-blends
/// the cached plate into the render.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AiDenoise {
    /// Whether the cached AI plate replaces the manual NR stage.
    #[serde(default)]
    pub enabled: bool,
    /// Blend amount, 0..=100. The default is Lightroom's 50.
    #[serde(default = "default_ai_denoise_amount")]
    pub amount: f32,
}

fn default_ai_denoise_amount() -> f32 {
    50.0
}

impl Default for AiDenoise {
    fn default() -> Self {
        Self {
            enabled: false,
            amount: default_ai_denoise_amount(),
        }
    }
}

/// One Color Grading wheel: hue picks the tint direction, saturation its
/// strength, and luminance lifts or drops the wheel's tonal band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct GradeWheel {
    /// Tint hue in degrees, 0..=360.
    #[serde(default)]
    pub hue: f32,
    /// Tint strength, 0..=100. Zero makes hue inert.
    #[serde(default)]
    pub sat: f32,
    /// Band lightness, -100..=100.
    #[serde(default)]
    pub luma: f32,
}

/// Lightroom-style Color Grading settings shared verbatim by global develop
/// settings and per-mask adjustments.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorGrade {
    #[serde(default)]
    pub shadows: GradeWheel,
    #[serde(default)]
    pub midtones: GradeWheel,
    #[serde(default)]
    pub highlights: GradeWheel,
    #[serde(default)]
    pub global: GradeWheel,
    /// Band overlap, 0..=100. Lightroom's default is 50.
    #[serde(default = "default_grade_blending")]
    pub blending: f32,
    /// Crossover shift, -100..=100; positive gives highlights more reach.
    #[serde(default)]
    pub balance: f32,
}

fn default_grade_blending() -> f32 {
    50.0
}

impl Default for ColorGrade {
    fn default() -> Self {
        ColorGrade {
            shadows: GradeWheel::default(),
            midtones: GradeWheel::default(),
            highlights: GradeWheel::default(),
            global: GradeWheel::default(),
            blending: default_grade_blending(),
            balance: 0.0,
        }
    }
}

impl ColorGrade {
    /// True when no wheel can change a pixel. Hue, blending, and balance are
    /// inert unless at least one saturation or luminance value is non-zero.
    pub fn is_identity(&self) -> bool {
        [self.shadows, self.midtones, self.highlights, self.global]
            .iter()
            .all(|wheel| wheel.sat == 0.0 && wheel.luma == 0.0)
    }
}

/// A crop rectangle in normalized [0,1] coordinates relative to the oriented
/// image, plus a straightening angle in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            angle: 0.0,
        }
    }
}

impl Crop {
    /// Whether this crop is the full-frame, unrotated identity.
    pub fn is_full_frame(&self) -> bool {
        *self == Crop::default()
    }

    /// This crop's final-frame pixel dims for an oriented frame of `ow`×`oh`
    /// pixels — matching `apply_crop_straighten`'s output dims.
    pub fn final_dims(&self, ow: f32, oh: f32) -> (f32, f32) {
        (
            (self.width * ow).max(1.0).round().max(1.0),
            (self.height * oh).max(1.0).round().max(1.0),
        )
    }

    /// Map a normalized point of this crop's final frame to oriented-frame
    /// pixels — the crop sampler's own forward formula (offset from the crop
    /// center, rotated by `R(−angle)` into the source).
    pub fn uv_to_oriented(&self, uv: [f32; 2], ow: f32, oh: f32) -> [f32; 2] {
        let (fw, fh) = self.final_dims(ow, oh);
        let crop_w = (self.width * ow).max(1.0);
        let crop_h = (self.height * oh).max(1.0);
        let center_x = self.x * ow + crop_w / 2.0;
        let center_y = self.y * oh + crop_h / 2.0;
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let dx = uv[0] * fw - fw / 2.0;
        let dy = uv[1] * fh - fh / 2.0;
        [
            center_x + (cos * dx + sin * dy),
            center_y + (-sin * dx + cos * dy),
        ]
    }

    /// Map an oriented-frame pixel position to this crop's normalized
    /// final-frame coords — the exact inverse of [`Self::uv_to_oriented`].
    /// Values may fall outside `[0,1]` for pixels the final frame doesn't
    /// cover.
    pub fn oriented_to_uv(&self, px: [f32; 2], ow: f32, oh: f32) -> [f32; 2] {
        let (fw, fh) = self.final_dims(ow, oh);
        let crop_w = (self.width * ow).max(1.0);
        let crop_h = (self.height * oh).max(1.0);
        let center_x = self.x * ow + crop_w / 2.0;
        let center_y = self.y * oh + crop_h / 2.0;
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (ax, ay) = (px[0] - center_x, px[1] - center_y);
        let dx = cos * ax - sin * ay;
        let dy = sin * ax + cos * ay;
        [(dx + fw / 2.0) / fw, (dy + fh / 2.0) / fh]
    }

    /// Re-express a normalized point of `self`'s final frame in `other`'s
    /// final frame, for an oriented frame of `ow`×`oh` pixels. The identity
    /// when `self == other` (#270): the common case of an un-moved anchor
    /// takes no float path at all, so it stays bit-identical.
    pub fn remap_uv(&self, other: &Crop, uv: [f32; 2], ow: f32, oh: f32) -> [f32; 2] {
        if self == other {
            return uv;
        }
        other.oriented_to_uv(self.uv_to_oriented(uv, ow, oh), ow, oh)
    }

    /// Convert a size fraction of `self`'s long edge into the fraction of
    /// `other`'s long edge that spans the same pixel extent.
    pub fn remap_size(&self, other: &Crop, size: f32, ow: f32, oh: f32) -> f32 {
        if self == other {
            return size;
        }
        let (aw, ah) = self.final_dims(ow, oh);
        let (bw, bh) = other.final_dims(ow, oh);
        size * aw.max(ah) / bw.max(bh).max(1.0)
    }
}

/// Local adjustments applied within one [`Mask`] — a subset of the global
/// sliders, in the same units/ranges, applied display-referred where the
/// global tone/color adjustments run.
///
/// [`Self::dehaze`] is the *same* math as the global slider, merely scoped:
/// dehaze is a value-domain veil term plus a chroma gain, so it folds into the
/// per-mask tone LUT exactly. [`Self::temp`]/[`Self::tint`]/[`Self::hue`]
/// have no global counterpart to reuse — global white balance is a
/// camera-space gain applied *before* the color matrix, and it doesn't commute
/// with it, so a local pass (which only ever sees display-referred pixels)
/// cannot replay it. They use Lightroom's own model instead: a relative,
/// luma-preserving working-space shift (see `render::local_wb_gains`).
///
/// Per-field `#[serde(default)]` so masks serialized before a future slider
/// existed keep loading (the same discipline as [`DevelopSettings`] itself).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LocalAdjustments {
    /// Exposure in stops (EV), default 0.0.
    #[serde(default)]
    pub exposure: f32,
    /// Tone, each -100..=100.
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub highlights: f32,
    #[serde(default)]
    pub shadows: f32,
    #[serde(default)]
    pub whites: f32,
    #[serde(default)]
    pub blacks: f32,
    /// Color, each -100..=100.
    #[serde(default)]
    pub vibrance: f32,
    #[serde(default)]
    pub saturation: f32,
    /// Local white balance, each -100..=100 — *relative* shifts (Lightroom's
    /// local Temp/Tint scale), not the global panel's absolute Kelvin/tint.
    /// `+temp` warms, `+tint` goes magenta.
    #[serde(default)]
    pub temp: f32,
    #[serde(default)]
    pub tint: f32,
    /// Hue rotation, -100..=100 mapped to a full ±180° turn of the color
    /// wheel, leaving saturation and value untouched.
    #[serde(default)]
    pub hue: f32,
    /// Dehaze, -100..=100 (+ cuts haze, − adds it) — the global slider's veil,
    /// contrast, and chroma terms scoped to this mask.
    #[serde(default)]
    pub dehaze: f32,
    /// Color Grading wheels, using the same display-referred math as the
    /// global panel but scoped to this mask.
    #[serde(default)]
    pub color_grade: ColorGrade,
    /// Local unsharp-mask boost, 0..=100 — an *extra* sharpening pass layered
    /// on top of the whole edit (including the global Detail-panel Sharpen),
    /// scoped to this mask. Unlike [`Self::dehaze`] it does not replay the
    /// global slider's own math: there is no single per-mask radius/detail/
    /// masking to reuse, so this fixes those at the global default (radius
    /// 1.0, detail 25, no edge masking) and only the amount varies. 0 is a
    /// no-op (the same `#[serde(default)]` discipline as the rest).
    #[serde(default)]
    pub sharpness: f32,
    /// Local noise reduction, 0..=100 — unlike every other field here, this
    /// is an *absolute* replacement of the region's denoise strength, not an
    /// add-on-top: Lightroom's masking-panel Noise slider sets how strongly
    /// the masked region is denoised, independent of the global Detail panel's
    /// Color/Luminance amounts, and "stacking" extra denoising on top of an
    /// already-denoised region has no natural meaning. A single slider drives
    /// both the color and luminance passes at this same amount (the global
    /// panel's two-slider split isn't exposed per-mask). 0 is a no-op.
    #[serde(default)]
    pub noise: f32,
}

impl LocalAdjustments {
    /// True when every slider is at rest (the mask changes nothing).
    pub fn is_identity(&self) -> bool {
        *self == LocalAdjustments::default()
    }
}

/// One point of a brush stroke, in normalized `[0,1]` coordinates of the
/// **cropped, oriented** frame (the image the user sees), so masks track crop
/// and orientation edits by construction. `pressure` (0..=1, stylus) scales
/// the paint deposit; mouse input records 1.0.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokePoint {
    pub pos: [f32; 2],
    pub pressure: f32,
}

/// One brush stroke: a polyline of [`StrokePoint`]s stamped as overlapping
/// soft discs. Stored as vectors (never a baked bitmap) so the mask stays
/// resolution-independent, non-destructive, and small in the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushStroke {
    pub points: Vec<StrokePoint>,
    /// Stamp radius as a fraction of the cropped frame's **long edge** —
    /// the geometry chain never rescales, so this maps to an exact circle
    /// at any render resolution.
    pub size: f32,
    /// 0..=1: fraction of the radius over which coverage falls smoothly to
    /// zero (0 = hard-edged disc, 1 = falloff from the center out).
    pub feather: f32,
    /// Paint deposited per stamp, 0..=1 (stamps along a stroke accumulate).
    pub flow: f32,
    /// Ceiling on this stroke's accumulated coverage, 0..=1.
    pub density: f32,
    /// Subtract this stroke from the mask instead of adding to it.
    pub erase: bool,
    /// Lightroom's "Auto Mask": gate each stamp on how close the underlying
    /// pixel's color is to the sample under that stamp's center, so a stroke
    /// stops at edges instead of bleeding across them. Applies to erase
    /// strokes too. `#[serde(default)]` keeps `false` — today's behavior —
    /// for catalogs written before this existed, so they render unchanged.
    #[serde(default)]
    pub auto_mask: bool,
}

/// How a mask's coverage is defined. Every variant compiles down to the same
/// per-pixel `[0,1]` coverage buffer, so all mask types share one apply path.
/// AI selections (P4) become further variants here. All positions are in
/// normalized `[0,1]` coordinates of the **cropped, oriented** frame, like
/// [`BrushStroke`] points, so gradients track crop/orientation for free.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaskGeometry {
    Brush {
        strokes: Vec<BrushStroke>,
    },
    /// Linear gradient (P3): coverage ramps from 0 at the `start` line to 1 at
    /// the `end` line (both perpendicular to `start→end`), clamped to 0 before
    /// `start` and 1 past `end`. The endpoint spacing *is* the feather band, as
    /// in Lightroom's linear gradient.
    Linear {
        start: [f32; 2],
        end: [f32; 2],
    },
    /// Elliptical radial gradient (P3): coverage is 1 inside the inner ellipse
    /// and feathers to 0 at the boundary. `radius` is per-axis (`[rx, ry]`, each
    /// a fraction of the final frame's width/height), so the GUI can keep it
    /// circular on screen; `feather` (0..=1) is the fraction of the radius over
    /// which it falls off. `angle` rotates the ellipse counter-clockwise (in
    /// degrees) about `center` in normalized frame space, so it can tilt like a
    /// Lightroom radial gradient; `#[serde(default)]` keeps `angle = 0` (today's
    /// axis-aligned behavior) for catalogs written before rotation existed. Use
    /// the mask's `invert` for the outside-the-ellipse effect (Lightroom's
    /// default radial).
    Radial {
        center: [f32; 2],
        radius: [f32; 2],
        feather: f32,
        #[serde(default)]
        angle: f32,
    },
    /// Axis-aligned rectangle: coverage is 1 inside `[min, max]` (opposite
    /// corners in normalized frame coords) and feathers to 0 across the edges.
    /// `feather` (0..=1) is the fraction of the rectangle's half-extent over
    /// which each edge rolls off inward (0 = hard box, 1 = feathered to the
    /// center), the same "fraction of the size" feel as the radial's feather.
    /// Used to constrain a mask to a region (Lightroom's "Intersect with →
    /// Rectangle", issue #267); like the gradients it is a pure analytic
    /// function of position, so it needs no baking and tracks crop/orientation
    /// for free.
    Rect {
        min: [f32; 2],
        max: [f32; 2],
        #[serde(default)]
        feather: f32,
    },
    /// A baked coverage raster (P4): `width`×`height` grid of `u8` coverage
    /// levels (0 = none, 255 = full) spanning the full `[0,1]²` cropped,
    /// oriented frame, sampled bilinearly. This is how AI selections persist —
    /// the model runs once at creation and the resulting coverage is stored,
    /// so rendering never needs the model (and can't drift across model
    /// versions). Serialized zlib-compressed + base64 (see [`raster_codec`]);
    /// in memory it stays a raw buffer for fast sampling.
    Raster {
        width: u32,
        height: u32,
        #[serde(with = "raster_codec")]
        data: Vec<u8>,
        /// Which AI selection baked this raster, for the mask list's label
        /// (#236). `None` in catalogs written before targets existed, where the
        /// only possible source was Select Subject.
        #[serde(default)]
        source: Option<RasterSource>,
    },
}

/// The AI selection a [`MaskGeometry::Raster`] came from.
///
/// An enum rather than a `String` so [`MaskGeometry`] stays `Clone`-cheap and
/// the GUI's label lookup can return `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RasterSource {
    Subject,
    Background,
    Sky,
    Vegetation,
    Water,
    Building,
    Person,
    Ground,
}

impl RasterSource {
    /// Label for the mask list.
    pub const fn label(self) -> &'static str {
        match self {
            RasterSource::Subject => "Subject",
            RasterSource::Background => "Background",
            RasterSource::Sky => "Sky",
            RasterSource::Vegetation => "Vegetation",
            RasterSource::Water => "Water",
            RasterSource::Building => "Building",
            RasterSource::Person => "Person",
            RasterSource::Ground => "Ground",
        }
    }
}

impl MaskGeometry {
    /// Bake a `[0,1]` coverage buffer (row-major, `width`×`height`) into a
    /// [`MaskGeometry::Raster`], quantizing to `u8`.
    pub fn raster_from_coverage(width: u32, height: u32, coverage: &[f32]) -> Self {
        Self::raster_from_coverage_with_source(width, height, coverage, None)
    }

    /// [`Self::raster_from_coverage`], recording which AI selection produced it
    /// so the mask list can name it (#236).
    pub fn raster_from_coverage_with_source(
        width: u32,
        height: u32,
        coverage: &[f32],
        source: Option<RasterSource>,
    ) -> Self {
        debug_assert_eq!(coverage.len(), (width as usize) * (height as usize));
        let data = coverage
            .iter()
            .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect();
        MaskGeometry::Raster {
            width,
            height,
            data,
            source,
        }
    }

    /// Bake the *complement* (`1 - coverage`) of a coverage buffer into a
    /// [`MaskGeometry::Raster`]. Used by Select Background (#269): running the
    /// subject model and baking the inverted coverage keeps the resulting
    /// component self-contained — its own [`invert`](MaskComponent::invert)
    /// flag and range/combine still compose on top, as they would for any other
    /// raster — rather than depending on a component-level invert.
    pub fn raster_from_coverage_inverted(width: u32, height: u32, coverage: &[f32]) -> Self {
        Self::raster_from_coverage_inverted_with_source(width, height, coverage, None)
    }

    /// [`Self::raster_from_coverage_inverted`], recording its AI source (#236).
    pub fn raster_from_coverage_inverted_with_source(
        width: u32,
        height: u32,
        coverage: &[f32],
        source: Option<RasterSource>,
    ) -> Self {
        debug_assert_eq!(coverage.len(), (width as usize) * (height as usize));
        let data = coverage
            .iter()
            .map(|c| ((1.0 - c.clamp(0.0, 1.0)) * 255.0).round() as u8)
            .collect();
        MaskGeometry::Raster {
            width,
            height,
            data,
            source,
        }
    }
}

/// Serde codec for [`MaskGeometry::Raster`] data: zlib-compress then base64 so
/// a ~1 MB coverage grid stores as tens of KB of JSON instead of a megabyte of
/// number literals. Decode is the exact inverse; corrupt input is a data error,
/// not a panic.
mod raster_codec {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::io::{Read, Write};

    pub fn serialize<S: Serializer>(data: &[u8], ser: S) -> Result<S::Ok, S::Error> {
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(data).map_err(serde::ser::Error::custom)?;
        let compressed = enc.finish().map_err(serde::ser::Error::custom)?;
        STANDARD.encode(compressed).serialize(ser)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<u8>, D::Error> {
        let b64 = String::deserialize(de)?;
        let compressed = STANDARD
            .decode(b64.as_bytes())
            .map_err(serde::de::Error::custom)?;
        let mut data = Vec::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice())
            .read_to_end(&mut data)
            .map_err(serde::de::Error::custom)?;
        Ok(data)
    }
}

fn default_mask_opacity() -> f32 {
    1.0
}

/// How a component's coverage combines with the components before it in a mask,
/// matching Lightroom's mask-component model. The first component of a mask is
/// always the base (its op is ignored — it composites onto empty coverage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombineOp {
    /// Union: `max(existing, this)` (Lightroom "Add").
    #[default]
    Add,
    /// Difference: `existing * (1 - this)` (Lightroom "Subtract").
    Subtract,
    /// Restriction: `existing * this` (Lightroom "Intersect").
    Intersect,
}

/// Which underlying-pixel channel a [`RangeMask`] gates on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RangeChannel {
    /// Perceptual luminance of the display-referred pixel.
    #[default]
    Luminance,
    Red,
    Green,
    Blue,
}

/// A range refinement (P3): scale a component's coverage by how well the
/// underlying pixel's `channel` value falls inside `[low, high]`, with a soft
/// `feather` rolloff at each edge — Lightroom's luminance/color range masks.
/// Values are display-referred, `0..=1`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RangeMask {
    #[serde(default)]
    pub channel: RangeChannel,
    pub low: f32,
    pub high: f32,
    /// Fraction of the band width over which the edges roll off (0 = hard).
    #[serde(default)]
    pub feather: f32,
}

impl Default for RangeMask {
    fn default() -> Self {
        RangeMask {
            channel: RangeChannel::Luminance,
            low: 0.0,
            high: 1.0,
            feather: 0.25,
        }
    }
}

impl RangeMask {
    /// The `[0,1]` gate weight for a display-referred pixel `rgb`.
    pub fn weight(&self, rgb: [f32; 3]) -> f32 {
        let v = match self.channel {
            RangeChannel::Luminance => 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2],
            RangeChannel::Red => rgb[0],
            RangeChannel::Green => rgb[1],
            RangeChannel::Blue => rgb[2],
        };
        let (lo, hi) = (self.low.min(self.high), self.low.max(self.high));
        let f = (self.feather.clamp(0.0, 1.0) * (hi - lo)).max(1e-6);
        // Ramp up from lo-f→lo, full across [lo,hi], down from hi→hi+f.
        let rising = ((v - (lo - f)) / f).clamp(0.0, 1.0);
        let falling = (((hi + f) - v) / f).clamp(0.0, 1.0);
        rising.min(falling)
    }
}

/// One geometry contribution to a mask: its coverage region, how it combines
/// with the components before it, and an optional range gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskComponent {
    pub geometry: MaskGeometry,
    #[serde(default)]
    pub op: CombineOp,
    /// Apply to the *complement* of this component's coverage.
    #[serde(default)]
    pub invert: bool,
    /// Optional luminance/color range refinement.
    #[serde(default)]
    pub range: Option<RangeMask>,
    /// The crop (incl. straighten angle) whose final frame this component's
    /// coordinates are expressed in — its **anchor**. Coordinates stay glued
    /// to image content: a later crop change re-maps them through the anchor
    /// instead of re-interpreting them in the new frame (Lightroom behavior;
    /// see #270). `None` means "the settings' current crop":
    /// [`DevelopSettings::from_json`] resolves it to the file's own crop at
    /// load, so legacy catalogs render exactly as saved.
    ///
    /// `skip_serializing_if` keeps an un-anchored component's JSON
    /// byte-for-byte legacy-shaped (no `anchor` key at all) rather than an
    /// explicit `null` — so a settings value that never goes through
    /// [`DevelopSettings::from_json`]'s back-fill still round-trips through a
    /// pre-#270 shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Crop>,
}

impl MaskComponent {
    /// A plain additive component with the given geometry.
    pub fn new(geometry: MaskGeometry) -> Self {
        MaskComponent::with_op(geometry, CombineOp::Add)
    }

    /// A component with the given geometry and combine op — how the Lightroom
    /// Add/Subtract/Intersect tool rows create a component with its op preset
    /// (issue #267) instead of adding then flipping the Combine dropdown.
    pub fn with_op(geometry: MaskGeometry, op: CombineOp) -> Self {
        MaskComponent {
            geometry,
            op,
            invert: false,
            range: None,
            anchor: None,
        }
    }

    /// A component anchored to the crop it was authored under (#270).
    pub fn anchored(geometry: MaskGeometry, op: CombineOp, anchor: Crop) -> Self {
        MaskComponent {
            anchor: Some(anchor),
            ..MaskComponent::with_op(geometry, op)
        }
    }
}

/// One local-adjustment mask: a list of combined geometry [`MaskComponent`]s
/// and the adjustments applied within the resulting coverage.
///
/// Deserialized through [`MaskDe`] so masks written by P1/P2 (a single
/// `geometry` field) load as a one-component mask — no schema bump.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "MaskDe")]
pub struct Mask {
    pub components: Vec<MaskComponent>,
    pub adjustments: LocalAdjustments,
    /// Apply to the *complement* of the combined coverage.
    #[serde(default)]
    pub invert: bool,
    /// Overall strength multiplier on the coverage, 0..=1 (default 1).
    #[serde(default = "default_mask_opacity")]
    pub opacity: f32,
}

impl Mask {
    /// A mask with a single additive component of `geometry`.
    pub fn from_geometry(geometry: MaskGeometry) -> Self {
        Mask {
            components: vec![MaskComponent::new(geometry)],
            adjustments: LocalAdjustments::default(),
            invert: false,
            opacity: 1.0,
        }
    }

    /// True when resolving this mask needs the render's pre-local
    /// display-referred pixels: a range refinement, or an Auto Mask brush
    /// stroke. Masks that need neither never pay for the extra buffer.
    pub fn needs_pixels(&self) -> bool {
        !self.adjustments.is_identity() && self.opacity > 0.0 && self.coverage_needs_pixels()
    }

    /// Whether the coverage itself depends on image pixels, independent of
    /// whether the mask currently has a visible local adjustment. The overlay
    /// uses this while a newly painted identity mask is still being edited.
    pub(crate) fn coverage_needs_pixels(&self) -> bool {
        self.components.iter().any(|component| {
            component.range.is_some()
                || matches!(
                    &component.geometry,
                    MaskGeometry::Brush { strokes } if strokes.iter().any(|stroke| stroke.auto_mask)
                )
        })
    }
}

/// Deserialization shim for [`Mask`]: accepts either the current `components`
/// list or a legacy single `geometry` (P1/P2), migrating the latter to one
/// additive component.
#[derive(Deserialize)]
struct MaskDe {
    #[serde(default)]
    components: Vec<MaskComponent>,
    #[serde(default)]
    geometry: Option<MaskGeometry>,
    adjustments: LocalAdjustments,
    #[serde(default)]
    invert: bool,
    #[serde(default = "default_mask_opacity")]
    opacity: f32,
}

impl From<MaskDe> for Mask {
    fn from(d: MaskDe) -> Self {
        let mut components = d.components;
        if components.is_empty() {
            if let Some(geometry) = d.geometry {
                components.push(MaskComponent::new(geometry));
            }
        }
        Mask {
            components,
            adjustments: d.adjustments,
            invert: d.invert,
            opacity: d.opacity,
        }
    }
}

/// The complete set of develop adjustments for one photo (or virtual copy).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DevelopSettings {
    pub version: u32,

    /// Base look (`#[serde(default)]` so catalogs predating the field load as
    /// [`Profile::Camera`] without a schema bump).
    #[serde(default)]
    pub profile: Profile,

    pub white_balance: WhiteBalance,

    /// Exposure in stops (EV), default 0.0.
    pub exposure: f32,
    /// Contrast, -100..=100.
    pub contrast: f32,
    /// Tone region adjustments, each -100..=100.
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,

    /// Color, each -100..=100.
    pub vibrance: f32,
    pub saturation: f32,

    /// Dehaze, -100..=100 (+ cuts haze, − adds it). `#[serde(default)]` so
    /// catalogs predating the field load as 0.
    #[serde(default)]
    pub dehaze: f32,

    /// Color Grading, after global color and before Detail. Older catalogs
    /// load the identity grade without a schema bump.
    #[serde(default)]
    pub color_grade: ColorGrade,

    /// Detail-panel sharpening. `#[serde(default)]` so catalogs predating the
    /// field load with the Lightroom capture-sharpening defaults.
    #[serde(default)]
    pub sharpen: Sharpen,

    /// AI denoise. Old catalogs load this as disabled with amount 50.
    #[serde(default)]
    pub ai_denoise: AiDenoise,

    /// Detail-panel Color noise reduction, 0..=100. Catalogs predating the
    /// control load at 25, matching the former automatic chroma NR exactly.
    #[serde(default = "default_color_nr")]
    pub color_nr: f32,

    /// Detail-panel Luminance noise reduction, 0..=100. Zero preserves the
    /// pre-control render and is the serde default for older catalogs.
    #[serde(default)]
    pub luma_nr: f32,

    /// Geometry. `None` crop means full frame; orientation override rotates on
    /// top of the EXIF orientation (e.g. user-applied 90° turns).
    pub crop: Option<Crop>,
    pub orientation: Option<Orientation>,

    /// Local adjustment masks, applied in order after the global tone/color
    /// adjustments. `#[serde(default)]` so catalogs predating the field load
    /// with no masks.
    #[serde(default)]
    pub masks: Vec<Mask>,
}

impl Default for DevelopSettings {
    fn default() -> Self {
        DevelopSettings {
            version: DEVELOP_SCHEMA_VERSION,
            profile: Profile::default(),
            white_balance: WhiteBalance::default(),
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            dehaze: 0.0,
            color_grade: ColorGrade::default(),
            sharpen: Sharpen::default(),
            ai_denoise: AiDenoise::default(),
            color_nr: default_color_nr(),
            luma_nr: 0.0,
            crop: None,
            orientation: None,
            masks: Vec::new(),
        }
    }
}

impl DevelopSettings {
    /// True when no adjustment has been made (settings equal the default).
    pub fn is_identity(&self) -> bool {
        *self == DevelopSettings::default()
    }

    /// Reset to defaults (clears all edits).
    pub fn reset(&mut self) {
        *self = DevelopSettings::default();
    }

    /// Set one numeric develop control by name — the single name→field map
    /// shared by the CLI's `--set` and the Lightroom sweep table, so a new
    /// slider can't reach one consumer and silently miss the other. Returns
    /// `false` for unknown names (callers pick their own error policy).
    pub fn set_slider(&mut self, name: &str, v: f32) -> bool {
        match name {
            "exposure" => self.exposure = v,
            "contrast" => self.contrast = v,
            "highlights" => self.highlights = v,
            "shadows" => self.shadows = v,
            "whites" => self.whites = v,
            "blacks" => self.blacks = v,
            "vibrance" => self.vibrance = v,
            "saturation" => self.saturation = v,
            "dehaze" => self.dehaze = v,
            "grade_shadows_hue" => self.color_grade.shadows.hue = v,
            "grade_shadows_sat" => self.color_grade.shadows.sat = v,
            "grade_shadows_luma" => self.color_grade.shadows.luma = v,
            "grade_midtones_hue" => self.color_grade.midtones.hue = v,
            "grade_midtones_sat" => self.color_grade.midtones.sat = v,
            "grade_midtones_luma" => self.color_grade.midtones.luma = v,
            "grade_highlights_hue" => self.color_grade.highlights.hue = v,
            "grade_highlights_sat" => self.color_grade.highlights.sat = v,
            "grade_highlights_luma" => self.color_grade.highlights.luma = v,
            "grade_global_hue" => self.color_grade.global.hue = v,
            "grade_global_sat" => self.color_grade.global.sat = v,
            "grade_global_luma" => self.color_grade.global.luma = v,
            "grade_blending" => self.color_grade.blending = v,
            "grade_balance" => self.color_grade.balance = v,
            "sharpen_amount" => self.sharpen.amount = v,
            "sharpen_radius" => self.sharpen.radius = v,
            "sharpen_detail" => self.sharpen.detail = v,
            "sharpen_masking" => self.sharpen.masking = v,
            "ai_denoise_amount" => self.ai_denoise.amount = v,
            "color_nr" => self.color_nr = v,
            "luma_nr" => self.luma_nr = v,
            "temperature" => self.white_balance = self.white_balance.with_temperature(v),
            "tint" => self.white_balance = self.white_balance.with_tint(v),
            _ => return false,
        }
        true
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        let mut d: DevelopSettings = serde_json::from_str(s)?;
        // Anchor back-fill (#270): components serialized before anchors
        // existed hold coordinates in the frame of the crop they were saved
        // with — which for a stored catalog is exactly the settings' own crop.
        // Pinning that crop as the anchor preserves those renders bit-for-bit
        // while making any *future* crop change leave the masks glued to
        // image content.
        let anchor = d.crop.unwrap_or_default();
        for m in &mut d.masks {
            for c in &mut m.components {
                c.anchor.get_or_insert(anchor);
            }
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_identity() {
        assert!(DevelopSettings::default().is_identity());
    }

    #[test]
    fn ai_denoise_defaults_and_slider_round_trip() {
        let mut settings = DevelopSettings::default();
        assert!(!settings.ai_denoise.enabled);
        assert_eq!(settings.ai_denoise.amount, 50.0);
        assert!(settings.set_slider("ai_denoise_amount", 72.0));
        assert_eq!(settings.ai_denoise.amount, 72.0);
        let old = serde_json::to_string(&DevelopSettings::default()).unwrap();
        assert_eq!(
            DevelopSettings::from_json(&old).unwrap().ai_denoise.amount,
            50.0
        );
    }

    #[test]
    fn crop_uv_maps_round_trip_through_the_oriented_frame() {
        // `oriented_to_uv` must be the exact inverse of `uv_to_oriented` for
        // any crop (offset, aspect-changed, straightened) and any point,
        // since every mask geometry relies on that round trip (#270).
        let crops = [
            Crop::default(),
            Crop {
                x: 0.1,
                y: 0.2,
                width: 0.6,
                height: 0.5,
                angle: 0.0,
            },
            Crop {
                x: 0.0,
                y: 0.3,
                width: 0.9,
                height: 0.2,
                angle: -15.0,
            },
            Crop {
                x: 0.25,
                y: 0.1,
                width: 0.4,
                height: 0.75,
                angle: 33.0,
            },
        ];
        let (ow, oh) = (137.0, 89.0);
        for crop in crops {
            for uv in [[0.0, 0.0], [1.0, 1.0], [0.5, 0.5], [0.1, 0.9], [0.8, 0.35]] {
                let oriented = crop.uv_to_oriented(uv, ow, oh);
                let back = crop.oriented_to_uv(oriented, ow, oh);
                assert!(
                    (back[0] - uv[0]).abs() < 1e-4 && (back[1] - uv[1]).abs() < 1e-4,
                    "crop {crop:?}, uv {uv:?}: round trip gave {back:?}"
                );
            }
        }
    }

    #[test]
    fn remap_uv_is_the_identity_for_an_equal_crop() {
        // The D5 short-circuit: mapping through an unchanged crop must be
        // bit-identical, not merely close, so the overwhelmingly common case
        // (anchor == current crop) costs no float arithmetic (requirement 8).
        let crop = Crop {
            x: 0.15,
            y: 0.05,
            width: 0.7,
            height: 0.6,
            angle: 7.0,
        };
        for uv in [[0.0, 0.0], [0.5, 0.5], [0.3, 0.9], [1.0, 0.0]] {
            assert_eq!(crop.remap_uv(&crop, uv, 200.0, 150.0), uv);
        }
        // Also true for the default crop against itself.
        assert_eq!(
            Crop::default().remap_uv(&Crop::default(), [0.42, 0.17], 64.0, 64.0),
            [0.42, 0.17]
        );
    }

    #[test]
    fn remap_size_preserves_the_pixel_extent() {
        // A size fraction of one crop's long edge must convert to a fraction
        // of another crop's long edge that spans the identical pixel extent —
        // this is how a brush stamp's on-screen radius survives a crop change
        // to a different aspect (requirement 7).
        let (ow, oh) = (400.0, 300.0);
        let a = Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            angle: 0.0,
        };
        let b = Crop {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.25, // aspect-changed vs. `a`
            angle: 0.0,
        };
        let size = 0.2;
        let remapped = a.remap_size(&b, size, ow, oh);
        let (aw, ah) = a.final_dims(ow, oh);
        let (bw, bh) = b.final_dims(ow, oh);
        assert!(
            (size * aw.max(ah) - remapped * bw.max(bh)).abs() < 1e-3,
            "pixel extent drifted: {} vs {}",
            size * aw.max(ah),
            remapped * bw.max(bh)
        );
        // Identity crop: no-op, bit-identical (same short-circuit as remap_uv).
        assert_eq!(a.remap_size(&a, size, ow, oh), size);
    }

    #[test]
    fn legacy_radial_without_angle_defaults_to_zero() {
        // A radial serialized before rotation existed has no `angle` key; it must
        // still deserialize, defaulting to 0 (axis-aligned) so old catalogs load
        // unchanged (#244).
        let json = r#"{"type":"radial","center":[0.5,0.5],"radius":[0.3,0.2],"feather":0.5}"#;
        let geometry: MaskGeometry = serde_json::from_str(json).expect("legacy radial parses");
        match geometry {
            MaskGeometry::Radial {
                center,
                radius,
                feather,
                angle,
            } => {
                assert_eq!(center, [0.5, 0.5]);
                assert_eq!(radius, [0.3, 0.2]);
                assert_eq!(feather, 0.5);
                assert_eq!(angle, 0.0, "missing angle defaults to 0");
            }
            other => panic!("expected Radial, got {other:?}"),
        }
    }

    #[test]
    fn radial_angle_round_trips_through_serde() {
        let geometry = MaskGeometry::Radial {
            center: [0.4, 0.6],
            radius: [0.3, 0.2],
            feather: 0.5,
            angle: 37.5,
        };
        let json = serde_json::to_string(&geometry).unwrap();
        let back: MaskGeometry = serde_json::from_str(&json).unwrap();
        assert_eq!(geometry, back);
    }

    #[test]
    fn set_slider_reaches_every_control_and_rejects_unknown() {
        let mut s = DevelopSettings::default();
        for name in [
            "exposure",
            "contrast",
            "highlights",
            "shadows",
            "whites",
            "blacks",
            "vibrance",
            "saturation",
            "dehaze",
        ] {
            assert!(s.set_slider(name, 42.0), "unknown slider '{name}'");
        }
        assert_eq!(
            [
                s.exposure,
                s.contrast,
                s.highlights,
                s.shadows,
                s.whites,
                s.blacks,
                s.vibrance,
                s.saturation,
                s.dehaze
            ],
            [42.0; 9]
        );
        for name in [
            "sharpen_amount",
            "sharpen_radius",
            "sharpen_detail",
            "sharpen_masking",
        ] {
            assert!(s.set_slider(name, 7.0), "unknown slider '{name}'");
        }
        assert_eq!(
            (
                s.sharpen.amount,
                s.sharpen.radius,
                s.sharpen.detail,
                s.sharpen.masking
            ),
            (7.0, 7.0, 7.0, 7.0)
        );
        for name in [
            "grade_shadows_hue",
            "grade_shadows_sat",
            "grade_shadows_luma",
            "grade_midtones_hue",
            "grade_midtones_sat",
            "grade_midtones_luma",
            "grade_highlights_hue",
            "grade_highlights_sat",
            "grade_highlights_luma",
            "grade_global_hue",
            "grade_global_sat",
            "grade_global_luma",
            "grade_blending",
            "grade_balance",
        ] {
            assert!(s.set_slider(name, 23.0), "unknown slider '{name}'");
        }
        assert_eq!(
            [
                s.color_grade.shadows.hue,
                s.color_grade.shadows.sat,
                s.color_grade.shadows.luma,
                s.color_grade.midtones.hue,
                s.color_grade.midtones.sat,
                s.color_grade.midtones.luma,
                s.color_grade.highlights.hue,
                s.color_grade.highlights.sat,
                s.color_grade.highlights.luma,
                s.color_grade.global.hue,
                s.color_grade.global.sat,
                s.color_grade.global.luma,
                s.color_grade.blending,
                s.color_grade.balance,
            ],
            [23.0; 14]
        );
        assert!(s.set_slider("color_nr", 60.0));
        assert!(s.set_slider("luma_nr", 35.0));
        assert_eq!((s.color_nr, s.luma_nr), (60.0, 35.0));
        assert!(s.set_slider("temperature", 6500.0) && s.set_slider("tint", 12.0));
        assert_eq!(
            s.white_balance,
            WhiteBalance::Custom {
                temperature: 6500.0,
                tint: 12.0
            }
        );
        assert!(!s.set_slider("bogus", 1.0));
    }

    #[test]
    fn wb_helpers_seed_and_preserve_axes() {
        // From As-shot, setting one axis seeds the other from CUSTOM_WB_SEED.
        assert_eq!(
            WhiteBalance::AsShot.with_temperature(6000.0),
            WhiteBalance::Custom {
                temperature: 6000.0,
                tint: CUSTOM_WB_SEED.1,
            }
        );
        // From Custom, setting one axis preserves the other.
        let wb = WhiteBalance::Custom {
            temperature: 4800.0,
            tint: 12.0,
        };
        assert_eq!(
            wb.with_tint(-5.0),
            WhiteBalance::Custom {
                temperature: 4800.0,
                tint: -5.0,
            }
        );
    }

    #[test]
    fn profile_parses_displays_and_defaults_in_old_json() {
        // Every profile round-trips through its name (CLI `--set profile=` /
        // `--profile` path), and the serde wire name — maintained separately in
        // `rename_all` — stays in lock-step with `name()`.
        for p in Profile::ALL {
            assert_eq!(p.name().parse::<Profile>(), Ok(p));
            assert_eq!(serde_json::to_string(&p).unwrap(), format!("\"{p}\""));
        }
        assert_eq!(" Linear ".parse::<Profile>(), Ok(Profile::Linear));
        assert!("velvia".parse::<Profile>().is_err());

        // Catalogs serialized before the field existed load as Camera.
        let old = DevelopSettings::default().to_json().unwrap();
        let old = old.replace("\"profile\":\"camera\",", "");
        assert!(!old.contains("profile"), "field should be stripped: {old}");
        let back = DevelopSettings::from_json(&old).unwrap();
        assert_eq!(back.profile, Profile::Camera);
        assert!(back.is_identity());
    }

    #[test]
    fn sharpen_defaults_to_lr_capture_sharpening_in_old_json() {
        // The committed defaults are Lightroom's raw-file Detail defaults…
        let d = Sharpen::default();
        assert_eq!(
            (d.amount, d.radius, d.detail, d.masking),
            (40.0, 1.0, 25.0, 0.0)
        );

        // …and catalogs serialized before the field existed load those same
        // defaults (not zeros), so old photos pick up capture sharpening too.
        let json = DevelopSettings::default().to_json().unwrap();
        let stripped = strip_sharpen_object(&json);
        assert!(
            !stripped.contains("sharpen"),
            "field should be stripped: {stripped}"
        );
        let back = DevelopSettings::from_json(&stripped).unwrap();
        assert_eq!(back.sharpen, Sharpen::default());
        assert!(back.is_identity());
    }

    #[test]
    fn noise_reduction_defaults_roundtrip_and_load_in_old_json() {
        let defaults = DevelopSettings::default();
        assert_eq!((defaults.color_nr, defaults.luma_nr), (25.0, 0.0));

        let edited = DevelopSettings {
            color_nr: 72.5,
            luma_nr: 34.0,
            ..Default::default()
        };
        assert_eq!(
            DevelopSettings::from_json(&edited.to_json().unwrap()).unwrap(),
            edited
        );

        let old = defaults.to_json().unwrap();
        let old = old.replace("\"color_nr\":25.0,", "");
        let old = old.replace("\"luma_nr\":0.0,", "");
        assert!(!old.contains("color_nr") && !old.contains("luma_nr"));
        let back = DevelopSettings::from_json(&old).unwrap();
        assert_eq!((back.color_nr, back.luma_nr), (25.0, 0.0));
        assert!(back.is_identity());

        let mut reset = edited;
        reset.reset();
        assert_eq!((reset.color_nr, reset.luma_nr), (25.0, 0.0));
        assert!(reset.is_identity());
    }

    /// Remove the serialized `"sharpen":{…}` object from a settings JSON.
    fn strip_sharpen_object(json: &str) -> String {
        let start = json.find("\"sharpen\":").expect("sharpen serialized");
        let open = json[start..].find('{').unwrap() + start;
        let close = json[open..].find('}').unwrap() + open;
        // Also drop the trailing comma after the object.
        let mut out = String::new();
        out.push_str(&json[..start]);
        let rest = &json[close + 1..];
        out.push_str(rest.strip_prefix(',').unwrap_or(rest));
        out
    }

    #[test]
    fn edited_is_not_identity() {
        let mut d = DevelopSettings {
            exposure: 0.5,
            ..Default::default()
        };
        assert!(!d.is_identity());
        d.reset();
        assert!(d.is_identity());
    }

    #[test]
    fn masks_default_empty_in_old_json() {
        // Catalogs serialized before the field existed load with no masks and
        // stay identity — the same no-schema-bump discipline as profile/dehaze.
        let json = DevelopSettings::default().to_json().unwrap();
        let stripped = json.replace(",\"masks\":[]", "");
        assert!(
            !stripped.contains("masks"),
            "field should be stripped: {stripped}"
        );
        let back = DevelopSettings::from_json(&stripped).unwrap();
        assert!(back.masks.is_empty());
        assert!(back.is_identity());
    }

    #[test]
    fn mask_roundtrips_and_defaults_optional_fields() {
        let mask = Mask {
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![
                        StrokePoint {
                            pos: [0.25, 0.5],
                            pressure: 1.0,
                        },
                        StrokePoint {
                            pos: [0.75, 0.5],
                            pressure: 0.5,
                        },
                    ],
                    size: 0.1,
                    feather: 0.5,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: false,
                }],
            })],
            adjustments: LocalAdjustments {
                exposure: 0.7,
                shadows: 40.0,
                ..Default::default()
            },
            invert: true,
            opacity: 0.8,
        };
        let d = DevelopSettings {
            masks: vec![mask],
            ..Default::default()
        };
        assert!(!d.is_identity());
        let json = d.to_json().unwrap();
        // `from_json` back-fills un-anchored components with the settings'
        // own crop (#270) — here the full-frame identity; everything else
        // round-trips unchanged, and a second round trip is stable.
        let back = DevelopSettings::from_json(&json).unwrap();
        let mut expected = d.clone();
        expected.masks[0].components[0].anchor = Some(Crop::default());
        assert_eq!(back, expected);
        assert_eq!(
            DevelopSettings::from_json(&back.to_json().unwrap()).unwrap(),
            expected
        );

        // A mask serialized without the serde-defaulted knobs loads with
        // invert off and full opacity.
        let bare: Mask = serde_json::from_str(
            r#"{"components":[{"geometry":{"type":"brush","strokes":[]}}],
                "adjustments":{"exposure":1.0}}"#,
        )
        .unwrap();
        assert!(!bare.invert);
        assert_eq!(bare.opacity, 1.0);
        assert_eq!(bare.adjustments.exposure, 1.0);
        assert_eq!(bare.adjustments.contrast, 0.0);
        assert_eq!(bare.components.len(), 1);
        assert_eq!(bare.components[0].op, CombineOp::Add);

        // A P1/P2 mask (single `geometry`, no `components`) migrates to one
        // additive component on load — no schema bump.
        let legacy: Mask = serde_json::from_str(
            r#"{"geometry":{"type":"brush","strokes":[]},"adjustments":{},"invert":true}"#,
        )
        .unwrap();
        assert_eq!(
            legacy.components.len(),
            1,
            "legacy geometry -> one component"
        );
        assert!(matches!(
            legacy.components[0].geometry,
            MaskGeometry::Brush { .. }
        ));
        assert_eq!(legacy.components[0].op, CombineOp::Add);
        assert!(legacy.invert);
    }

    #[test]
    fn brush_stroke_auto_mask_defaults_to_false_when_absent() {
        // Catalogs written before Auto Mask existed have no `auto_mask` key —
        // they must deserialize to `false`, today's behavior.
        let stroke: BrushStroke = serde_json::from_str(
            r#"{"points":[],"size":0.1,"feather":0.5,"flow":1.0,"density":1.0,"erase":false}"#,
        )
        .unwrap();
        assert!(!stroke.auto_mask);

        // A stroke with `auto_mask: true` round-trips.
        let with_auto_mask = BrushStroke {
            points: vec![],
            size: 0.1,
            feather: 0.5,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: true,
        };
        let json = serde_json::to_string(&with_auto_mask).unwrap();
        let back: BrushStroke = serde_json::from_str(&json).unwrap();
        assert_eq!(back, with_auto_mask);
        assert!(back.auto_mask);
    }

    #[test]
    fn masks_without_range_or_auto_mask_need_no_pixels() {
        // A plain brush mask with real adjustments but no range gate and no
        // auto-mask stroke never needs the pre-local buffer.
        let plain_stroke = BrushStroke {
            points: vec![],
            size: 0.1,
            feather: 0.5,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: false,
        };
        let mut mask = Mask {
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![plain_stroke.clone()],
            })],
            adjustments: LocalAdjustments {
                exposure: 0.5,
                ..Default::default()
            },
            invert: false,
            opacity: 1.0,
        };
        assert!(!mask.needs_pixels());

        // Setting `auto_mask` on the stroke flips it to true.
        let auto_mask_stroke = BrushStroke {
            auto_mask: true,
            ..plain_stroke.clone()
        };
        mask.components[0].geometry = MaskGeometry::Brush {
            strokes: vec![auto_mask_stroke],
        };
        assert!(mask.needs_pixels());

        // A ranged component also needs pixels, independent of auto_mask.
        let mut ranged = mask.clone();
        ranged.components[0].geometry = MaskGeometry::Brush {
            strokes: vec![plain_stroke.clone()],
        };
        ranged.components[0].range = Some(RangeMask::default());
        assert!(ranged.needs_pixels());

        // Identity adjustments or zero opacity short-circuit to false even
        // with an auto-mask stroke present.
        let mut identity_adjustments = mask.clone();
        identity_adjustments.adjustments = LocalAdjustments::default();
        assert!(!identity_adjustments.needs_pixels());

        let mut zero_opacity = mask.clone();
        zero_opacity.opacity = 0.0;
        assert!(!zero_opacity.needs_pixels());
    }

    #[test]
    fn from_json_anchors_legacy_components_to_the_files_own_crop() {
        // A catalog serialized before anchors existed stored mask coordinates
        // in the frame of its saved crop. Loading must pin that crop as each
        // component's anchor (#270) so the render is unchanged today and a
        // future crop edit can't move the mask.
        let crop = Crop {
            x: 0.1,
            y: 0.2,
            width: 0.6,
            height: 0.5,
            angle: -4.0,
        };
        let d = DevelopSettings {
            crop: Some(crop),
            masks: vec![Mask::from_geometry(MaskGeometry::Linear {
                start: [0.2, 0.1],
                end: [0.8, 0.9],
            })],
            ..Default::default()
        };
        assert_eq!(d.masks[0].components[0].anchor, None, "pre-serde: unset");
        let json = d.to_json().unwrap();
        assert!(
            !json.contains("anchor"),
            "None anchor must serialize away (legacy-shaped JSON): {json}"
        );
        let back = DevelopSettings::from_json(&json).unwrap();
        assert_eq!(back.masks[0].components[0].anchor, Some(crop));
        // An already-anchored component keeps its own anchor, even when the
        // settings' crop has since moved on.
        let mut moved = back.clone();
        moved.crop = Some(Crop::default());
        let back2 = DevelopSettings::from_json(&moved.to_json().unwrap()).unwrap();
        assert_eq!(back2.masks[0].components[0].anchor, Some(crop));
    }

    #[test]
    fn range_mask_weight_gates_by_channel() {
        // Hard luminance band [0.4, 0.6]: inside → 1, outside → 0.
        let hard = RangeMask {
            channel: RangeChannel::Luminance,
            low: 0.4,
            high: 0.6,
            feather: 0.0,
        };
        assert_eq!(hard.weight([0.5, 0.5, 0.5]), 1.0);
        assert_eq!(hard.weight([0.0, 0.0, 0.0]), 0.0);
        assert_eq!(hard.weight([1.0, 1.0, 1.0]), 0.0);

        // Feathered edges ramp between 0 and 1 just outside the band.
        let soft = RangeMask {
            feather: 0.5,
            ..hard
        };
        let w = soft.weight([0.32, 0.32, 0.32]);
        assert!(w > 0.0 && w < 1.0, "feathered edge ramps, got {w}");

        // Color channels select that channel directly.
        let red = RangeMask {
            channel: RangeChannel::Red,
            low: 0.5,
            high: 1.0,
            feather: 0.0,
        };
        assert_eq!(red.weight([0.8, 0.0, 0.0]), 1.0);
        assert_eq!(red.weight([0.2, 1.0, 1.0]), 0.0);
    }

    #[test]
    fn local_adjustments_identity() {
        assert!(LocalAdjustments::default().is_identity());
        assert!(!LocalAdjustments {
            saturation: 10.0,
            ..Default::default()
        }
        .is_identity());
        // The color/effects sliders count toward identity too, or a mask
        // carrying only a Dehaze or Hue edit would be silently dropped by
        // `LocalPass::build`'s identity fast path.
        for a in [
            LocalAdjustments {
                temp: 5.0,
                ..Default::default()
            },
            LocalAdjustments {
                tint: -5.0,
                ..Default::default()
            },
            LocalAdjustments {
                hue: 5.0,
                ..Default::default()
            },
            LocalAdjustments {
                dehaze: 5.0,
                ..Default::default()
            },
            LocalAdjustments {
                color_grade: ColorGrade {
                    shadows: GradeWheel {
                        sat: 5.0,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            LocalAdjustments {
                sharpness: 5.0,
                ..Default::default()
            },
            LocalAdjustments {
                noise: 5.0,
                ..Default::default()
            },
        ] {
            assert!(!a.is_identity(), "{a:?} read as identity");
        }
    }

    #[test]
    fn local_adjustments_without_color_fields_load_as_identity() {
        // A mask serialized before Temp/Tint/Hue/Dehaze/Color Grading/
        // Sharpness/Noise existed
        // must still load, with the new sliders at rest — so an existing
        // catalog renders exactly as it did. This is the whole reason the
        // fields are `#[serde(default)]` instead of a schema bump.
        let legacy = r#"{
            "exposure": 0.5, "contrast": 10.0, "highlights": 0.0,
            "shadows": 0.0, "whites": 0.0, "blacks": 0.0,
            "vibrance": 0.0, "saturation": 0.0
        }"#;
        let a: LocalAdjustments = serde_json::from_str(legacy).unwrap();
        assert_eq!(a.exposure, 0.5);
        assert_eq!(a.contrast, 10.0);
        assert_eq!(
            (a.temp, a.tint, a.hue, a.dehaze, a.sharpness, a.noise),
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
        );
        assert_eq!(a.color_grade, ColorGrade::default());

        // And the extended struct round-trips.
        let full = LocalAdjustments {
            temp: -20.0,
            tint: 35.0,
            hue: 60.0,
            dehaze: -15.0,
            color_grade: ColorGrade {
                highlights: GradeWheel {
                    hue: 35.0,
                    sat: 40.0,
                    luma: 10.0,
                },
                balance: -20.0,
                ..Default::default()
            },
            sharpness: 45.0,
            noise: 30.0,
            ..a
        };
        let back: LocalAdjustments =
            serde_json::from_str(&serde_json::to_string(&full).unwrap()).unwrap();
        assert_eq!(back, full);
    }

    #[test]
    fn color_grade_defaults_and_old_develop_json_are_identity() {
        let defaults = ColorGrade::default();
        assert!(defaults.is_identity());
        assert_eq!(defaults.blending, 50.0);
        assert!(ColorGrade {
            shadows: GradeWheel {
                hue: 220.0,
                ..Default::default()
            },
            balance: 75.0,
            ..Default::default()
        }
        .is_identity());

        let json = DevelopSettings::default().to_json().unwrap();
        let start = json
            .find("\"color_grade\":")
            .expect("color_grade serialized");
        let open = json[start..].find('{').unwrap() + start;
        let mut depth = 0;
        let close = json[open..]
            .char_indices()
            .find_map(|(offset, ch)| {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(open + offset);
                        }
                    }
                    _ => {}
                }
                None
            })
            .unwrap();
        let mut old = String::from(&json[..start]);
        let rest = &json[close + 1..];
        old.push_str(rest.strip_prefix(',').unwrap_or(rest));
        let back = DevelopSettings::from_json(&old).unwrap();
        assert_eq!(back.color_grade, defaults);
        assert!(back.is_identity());
    }

    #[test]
    fn json_roundtrip_including_custom_wb() {
        let d = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 6200.0,
                tint: 8.0,
            },
            contrast: -15.0,
            crop: Some(Crop {
                x: 0.1,
                y: 0.1,
                width: 0.8,
                height: 0.8,
                angle: 1.5,
            }),
            orientation: Some(Orientation::Rotate90),
            ..Default::default()
        };
        let json = d.to_json().unwrap();
        let back = DevelopSettings::from_json(&json).unwrap();
        assert_eq!(d, back);
    }

    #[test]
    fn raster_geometry_roundtrips_compressed() {
        // A raster mask (P4 AI selections) round-trips exactly, and its
        // payload serializes as one compressed base64 string, not a JSON
        // number array — a 64x64 grid must stay far under the ~12 KB the raw
        // numbers would take.
        let coverage: Vec<f32> = (0..64 * 64).map(|i| (i % 256) as f32 / 255.0).collect();
        let d = DevelopSettings {
            masks: vec![Mask::from_geometry(MaskGeometry::raster_from_coverage(
                64, 64, &coverage,
            ))],
            ..Default::default()
        };
        let json = d.to_json().unwrap();
        let mut expected = d.clone();
        expected.masks[0].components[0].anchor = Some(Crop::default()); // #270 back-fill
        assert_eq!(DevelopSettings::from_json(&json).unwrap(), expected);
        assert!(
            !json.contains("\"data\":["),
            "raster data must not serialize as a number array"
        );
        assert!(
            json.len() < 4096,
            "compressed raster JSON unexpectedly large: {} bytes",
            json.len()
        );
    }

    #[test]
    fn rect_geometry_roundtrips_and_feather_defaults() {
        // A Rect mask round-trips exactly through JSON, tagged "rect".
        let d = DevelopSettings {
            masks: vec![Mask::from_geometry(MaskGeometry::Rect {
                min: [0.2, 0.3],
                max: [0.8, 0.7],
                feather: 0.25,
            })],
            ..Default::default()
        };
        let json = d.to_json().unwrap();
        assert!(json.contains("\"type\":\"rect\""), "rect tag: {json}");
        let mut expected = d.clone();
        expected.masks[0].components[0].anchor = Some(Crop::default()); // #270 back-fill
        assert_eq!(DevelopSettings::from_json(&json).unwrap(), expected);

        // `feather` is serde-default, so a rect written without it loads as 0.
        let no_feather = r#"{"type":"rect","min":[0.1,0.1],"max":[0.5,0.5]}"#;
        let g: MaskGeometry = serde_json::from_str(no_feather).unwrap();
        assert_eq!(
            g,
            MaskGeometry::Rect {
                min: [0.1, 0.1],
                max: [0.5, 0.5],
                feather: 0.0,
            }
        );
    }

    #[test]
    fn with_op_presets_the_combine_op() {
        // The Add/Subtract/Intersect tool rows create a component with its op
        // preset; `new` stays the plain additive default.
        let g = || MaskGeometry::Rect {
            min: [0.0, 0.0],
            max: [1.0, 1.0],
            feather: 0.0,
        };
        assert_eq!(MaskComponent::new(g()).op, CombineOp::Add);
        assert_eq!(
            MaskComponent::with_op(g(), CombineOp::Subtract).op,
            CombineOp::Subtract
        );
        assert_eq!(
            MaskComponent::with_op(g(), CombineOp::Intersect).op,
            CombineOp::Intersect
        );
        // with_op leaves the other fields at their component defaults.
        let c = MaskComponent::with_op(g(), CombineOp::Intersect);
        assert!(!c.invert);
        assert!(c.range.is_none());
    }

    #[test]
    fn raster_from_coverage_inverted_is_the_complement() {
        // Select Background bakes 1 - coverage: a fully-covered subject pixel
        // becomes fully-uncovered background, and vice versa, with the same
        // clamp+quantize as the non-inverted bake.
        // Includes out-of-range inputs (-0.3, 1.7) to confirm the clamp runs
        // before the inversion, matching `raster_from_coverage`.
        let coverage = [0.0f32, 1.0, 0.25, -0.3, 1.7];
        let MaskGeometry::Raster {
            width,
            height,
            data: inv,
            ..
        } = MaskGeometry::raster_from_coverage_inverted(5, 1, &coverage)
        else {
            panic!("expected a raster");
        };
        assert_eq!((width, height), (5, 1));
        // 1-0=1→255, 1-1=0→0, 1-0.25=0.75→191, clamp(-0.3)=0→255, clamp(1.7)=1→0.
        assert_eq!(inv, vec![255, 0, 191, 255, 0]);
    }

    #[test]
    fn raster_without_a_source_key_loads_as_subject() {
        // Catalogs written before #236 have no `source`. They must still load,
        // and the only AI selection that could have made them was Subject —
        // so `None` is what the GUI renders as "Subject".
        let json = serde_json::to_string(&MaskGeometry::raster_from_coverage(2, 1, &[1.0, 0.0]))
            .expect("serializes");
        let stripped = json.replace(",\"source\":null", "");
        assert!(
            !stripped.contains("source"),
            "test needs a payload with no source key, got {stripped}"
        );
        let MaskGeometry::Raster { source, .. } =
            serde_json::from_str::<MaskGeometry>(&stripped).expect("legacy raster still loads")
        else {
            panic!("expected a raster");
        };
        assert_eq!(source, None);
    }

    #[test]
    fn raster_source_round_trips_and_labels() {
        for want in [
            RasterSource::Subject,
            RasterSource::Background,
            RasterSource::Sky,
            RasterSource::Vegetation,
            RasterSource::Water,
            RasterSource::Building,
            RasterSource::Person,
            RasterSource::Ground,
        ] {
            let baked =
                MaskGeometry::raster_from_coverage_with_source(2, 1, &[1.0, 0.0], Some(want));
            let json = serde_json::to_string(&baked).expect("serializes");
            let MaskGeometry::Raster { source, .. } =
                serde_json::from_str::<MaskGeometry>(&json).expect("round-trips")
            else {
                panic!("expected a raster");
            };
            assert_eq!(source, Some(want));
            assert!(!want.label().is_empty());
        }
    }

    #[test]
    fn the_plain_bake_constructors_record_no_source() {
        // Requirement: the pre-#236 constructors keep their exact behavior.
        for g in [
            MaskGeometry::raster_from_coverage(2, 1, &[1.0, 0.0]),
            MaskGeometry::raster_from_coverage_inverted(2, 1, &[1.0, 0.0]),
        ] {
            let MaskGeometry::Raster { source, .. } = g else {
                panic!("expected a raster");
            };
            assert_eq!(source, None);
        }
    }

    #[test]
    fn labeling_a_raster_does_not_change_its_coverage_bytes() {
        // The label is metadata: identical coverage must bake to identical data
        // whether or not a source is attached.
        let cov = [0.0f32, 0.5, 1.0];
        let MaskGeometry::Raster { data: plain, .. } =
            MaskGeometry::raster_from_coverage(3, 1, &cov)
        else {
            panic!("expected a raster");
        };
        let MaskGeometry::Raster { data: tagged, .. } =
            MaskGeometry::raster_from_coverage_with_source(3, 1, &cov, Some(RasterSource::Sky))
        else {
            panic!("expected a raster");
        };
        assert_eq!(plain, tagged);
    }

    #[test]
    fn corrupt_raster_data_is_an_error_not_a_panic() {
        for bad in [
            r#"{"type":"raster","width":2,"height":1,"data":"not base64!!"}"#,
            // Valid base64 of bytes that aren't a zlib stream.
            r#"{"type":"raster","width":2,"height":1,"data":"AAAA"}"#,
        ] {
            assert!(
                serde_json::from_str::<MaskGeometry>(bad).is_err(),
                "corrupt raster payload must fail to deserialize: {bad}"
            );
        }
    }
}
