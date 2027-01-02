//! Non-destructive edit model. [`DevelopSettings`] is a pure, serializable
//! description of adjustments. It never touches pixels itself — the render
//! pipeline interprets it. Every field defaults to an identity (no-op) value —
//! except [`Sharpen`], whose default is Lightroom's capture sharpening — so a
//! freshly imported photo has `DevelopSettings::default()` applied.

use serde::{Deserialize, Serialize};

use crate::{color::WorkingSpace, metadata::Orientation};

pub mod controls;
pub mod transfer;
mod v2_minor;
mod v2_options;
pub use v2_minor::{uses_v2_0, V2Minor};
pub use v2_options::{
    keep_v2_options, offers_v2_switch, smooths_mask_vibrance, use_v2_improvements,
};

/// Highest settings schema supported. ProPhoto opts into schema 2.
pub const DEVELOP_SCHEMA_VERSION: u32 = 2;
/// Keep ordinary recipes byte-compatible, including V2 upgrades.
const SRGB_SCHEMA_VERSION: u32 = 1;

/// Which Spiteroom rendering algorithms interpret the saved slider values.
/// Independent of both the settings schema and Adobe's XMP ProcessVersion.
/// Unsupported variants fail deserialization so edits cannot silently change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessVersion {
    #[default]
    V1,
    V2,
}

/// Existing Adaptive tone edits have no version and use a pointwise gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdaptiveToneVersion {
    #[default]
    Global,
    LocalContrast,
    /// Keep local contrast and recover near-white X-Trans channels progressively.
    LocalContrastV2,
    /// Use sensor evidence before denoising and weight X-Trans color donors.
    LocalContrastV3,
    /// Ease opposing Highlights and Shadows together while preserving the deepest lift.
    LocalContrastV4,
    /// Keep joint recovery and smooth over-white colors in the built-in Camera profile.
    LocalContrastV5,
    /// Sum covered Highlights and Shadows before calculating the scene gain.
    LocalContrastV6,
    /// Separate local weights when both tone controls brighten or both darken.
    LocalContrastV7,
    /// Keep V7 tone mapping, with neutral cast correction at every Highlights position.
    FixedRecovery,
    /// Order opposing Highlights and Shadows, including slider amounts from masks.
    LocalContrastV8,
    /// Use the same ordered gains with neutral cast correction.
    FixedRecoveryV8,
    /// Use continuous sensor estimates for clipped colors on Bayer and X-Trans.
    LocalContrastV9,
    /// Remember V9 while using the optional neutral cast correction.
    FixedRecoveryV9,
    /// Combine mask Exposure before profile rendering and highlight roll-off.
    LocalContrastV10,
    /// Keep V10 exposure order with neutral cast correction.
    FixedRecoveryV10,
    /// Distribute tone measurements across repeated patterns in the scene.
    LocalContrastV11,
    /// Keep V11 measurements with neutral cast correction.
    FixedRecoveryV11,
    /// Estimate local tone from neighboring sensor blocks on repeated detail.
    LocalContrastV12,
    /// Keep V12 local tone with neutral cast correction.
    FixedRecoveryV12,
    /// Extend positive Shadows into the midtones on high-contrast scenes.
    LocalContrastV13,
    /// Keep V13 Shadows with neutral cast correction.
    FixedRecoveryV13,
}

impl AdaptiveToneVersion {
    pub(crate) fn weighted_donors(self) -> bool {
        self == Self::LocalContrastV3 || self.joint_recovery()
    }

    pub(crate) fn joint_recovery(self) -> bool {
        matches!(self, Self::LocalContrastV4 | Self::LocalContrastV5) || self.combines_masks()
    }

    pub(crate) fn combines_masks(self) -> bool {
        self == Self::LocalContrastV6 || self.supports_fixed_recovery()
    }

    /// Recent revisions support the cast switch. Toggling it must keep the tone revision.
    pub fn supports_fixed_recovery(self) -> bool {
        matches!(self, Self::LocalContrastV7 | Self::FixedRecovery) || self.ordered_recovery()
    }

    pub(crate) fn ordered_recovery(self) -> bool {
        matches!(
            self,
            Self::LocalContrastV8
                | Self::FixedRecoveryV8
                | Self::LocalContrastV9
                | Self::FixedRecoveryV9
        ) || self.scene_exposure()
    }

    pub(crate) fn scene_exposure(self) -> bool {
        matches!(self, Self::LocalContrastV10 | Self::FixedRecoveryV10)
            || self.distributed_anchors()
    }

    pub(crate) fn distributed_anchors(self) -> bool {
        matches!(self, Self::LocalContrastV11 | Self::FixedRecoveryV11) || self.median_guide()
    }

    pub(crate) fn median_guide(self) -> bool {
        matches!(self, Self::LocalContrastV12 | Self::FixedRecoveryV12) || self.backlit_shadows()
    }

    pub(crate) fn backlit_shadows(self) -> bool {
        matches!(self, Self::LocalContrastV13 | Self::FixedRecoveryV13)
    }

    pub(crate) fn progressive_recovery(self) -> bool {
        self == Self::LocalContrastV2 || self.weighted_donors()
    }

    fn is_global(&self) -> bool {
        *self == Self::Global
    }
}

// Keep unversioned catalogs pinned even when new photos get a different default.
fn legacy_process() -> ProcessVersion {
    ProcessVersion::V1
}

/// Lightroom-compatible default Color noise-reduction amount. A named serde
/// default keeps catalogs written before #227 compatible without a schema
/// migration.
fn default_color_nr() -> f32 {
    25.0
}

fn default_nr_midpoint() -> f32 {
    50.0
}

fn is_default_nr_midpoint(value: &f32) -> bool {
    *value == default_nr_midpoint()
}

fn is_default_luma_contrast(value: &f32) -> bool {
    *value == 0.0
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
/// (Lightroom's Profile picker).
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
    /// Explicit local camera profile. Only the content ID belongs in edits.
    Dcp(crate::dcp::ProfileId),
}

impl Profile {
    /// Built-in profiles, in display order. DCP selection requires registration.
    pub const ALL: [Profile; 3] = [Profile::Camera, Profile::Monochrome, Profile::Linear];

    /// Canonical lowercase name: the serde wire form (must match
    /// `rename_all = "snake_case"` above) and the CLI parse/print form.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Camera => "camera",
            Profile::Monochrome => "monochrome",
            Profile::Linear => "linear",
            Profile::Dcp(_) => "dcp",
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
        match self {
            Profile::Dcp(id) => write!(f, "dcp:{id}"),
            _ => f.write_str(self.name()),
        }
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
    /// Whether AI denoise is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// New edits use 1..=100. Legacy edits may contain zero.
    #[serde(default = "default_ai_denoise_amount")]
    pub amount: f32,
    /// Luminance and Color to restore when switching AI off. V2.0 and older
    /// edits have no saved pair. They use the original RGB blend and NR bypass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_manual: Option<[f32; 2]>,
    /// Reconstruct sensor detail before inference and Amount blending.
    /// Missing in existing edits, which keep the original model input.
    #[serde(default, skip_serializing_if = "V2Minor::is_first")]
    pub input_version: V2Minor,
}

/// Enabling AI starts a fresh blend. A repeated enable (for example
/// on retry) must not overwrite the manual settings saved before it.
pub fn set_ai_denoise(settings: &mut DevelopSettings, enabled: bool) {
    if settings.ai_denoise.enabled == enabled {
        return;
    }
    if enabled && uses_v2_0(settings) {
        // Keep the RGB blend, which replaces manual noise reduction.
        if settings.ai_denoise.amount <= 0. {
            settings.ai_denoise.amount = default_ai_denoise_amount();
        }
    } else if enabled {
        settings.ai_denoise.prior_manual = Some([settings.luma_nr, settings.color_nr]);
        settings.ai_denoise.amount = AiDenoise::START_AMOUNT;
        settings.luma_nr = 0.;
        settings.color_nr = 0.;
    } else if let Some([luma, color]) = settings.ai_denoise.prior_manual.take() {
        settings.luma_nr = luma;
        settings.color_nr = color;
    }
    settings.ai_denoise.input_version = if enabled {
        V2Minor::V2_1
    } else {
        V2Minor::V2_0
    };
    settings.ai_denoise.enabled = enabled;
}

impl AiDenoise {
    /// AI owns its input version independently of the photo's rendering process.
    /// New inputs need distinct cache identities before a new version can be used.
    pub fn detailed_input(self) -> bool {
        match self.input_version {
            V2Minor::V2_0 => false,
            // V2.2 still uses the input of V2.1.
            V2Minor::V2_1 | V2Minor::V2_2 => true,
        }
    }

    /// Starting strength for a new activation without a user override.
    pub const START_AMOUNT: f32 = 30.;
    pub fn separate_chroma(self) -> bool {
        self.prior_manual.is_some()
    }

    pub fn set_amount(&mut self, value: f32) {
        let min = if self.separate_chroma() { 1. } else { 0. };
        if value.is_finite() {
            self.amount = value.clamp(min, 100.);
        }
    }

    /// At zero strength, keep the switch on but render with manual noise
    /// reduction. Only a positive blend needs an AI plate.
    pub fn requested(self) -> bool {
        self.enabled && self.amount > 0.
    }
}

fn default_ai_denoise_amount() -> f32 {
    50.0
}

impl Default for AiDenoise {
    fn default() -> Self {
        Self {
            enabled: false,
            amount: default_ai_denoise_amount(),
            prior_manual: None,
            input_version: V2Minor::V2_0,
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
    /// Gentler positive Vibrance on V2 Camera. Omitted on older edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_vibrance: bool,
    #[serde(default)]
    pub saturation: f32,
    /// Local white balance, each -300..=300 — *relative* shifts (Lightroom's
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
    /// Local noise reduction, 0..=100. By default this
    /// is an *absolute* replacement of the region's denoise strength, not an
    /// add-on-top: Lightroom's masking-panel Noise slider sets how strongly
    /// the masked region is denoised, independent of the global Detail panel's
    /// Color/Luminance amounts, and "stacking" extra denoising on top of an
    /// already-denoised region has no natural meaning. A single slider drives
    /// both the color and luminance passes at this same amount (the global
    /// panel's two-slider split isn't exposed per-mask). 0 is a no-op.
    #[serde(default)]
    pub noise: f32,
    /// In V2, use Noise as the blend toward the strongest local filter.
    /// Missing or false preserves the absolute setting on existing masks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blend_noise: bool,
}

impl LocalAdjustments {
    /// True when every slider is at rest (the mask changes nothing).
    pub fn is_identity(&self) -> bool {
        // Response choices have no effect at zero slider strength.
        Self {
            blend_noise: false,
            smooth_vibrance: false,
            ..*self
        } == Self::default()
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
        /// The frame of a burst file the selection was made from (#561).
        /// `None` before 0.6.0, where later frames got the first frame's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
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
            frame: None,
        }
    }

    /// Record which frame of its file a raster was selected from.
    pub fn with_frame(mut self, made_from: u32) -> Self {
        if let MaskGeometry::Raster { frame, .. } = &mut self {
            *frame = Some(made_from);
        }
        self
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
            frame: None,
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
    /// Optional component label. Omit for unnamed legacy recipes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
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
            name: None,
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
    /// Optional user label. Unnamed masks keep their original recipe bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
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
            name: None,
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
    name: Option<String>,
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
            name: d.name,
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

    #[serde(default = "legacy_process")]
    pub process_version: ProcessVersion,

    /// Which V2 processing to use. Omitted for 2.0, the only one 0.6.0 had.
    #[serde(default, skip_serializing_if = "V2Minor::is_first")]
    pub v2_minor: V2Minor,

    /// Opt-in so edits saved before scene-relative recovery keep their pixels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adaptive_tone: bool,
    #[serde(default, skip_serializing_if = "AdaptiveToneVersion::is_global")]
    pub adaptive_tone_version: AdaptiveToneVersion,

    /// Reconstruct fine edges from the RAW mosaic on V2. Keep the choice
    /// while AI denoise is in use so disabling AI restores the same edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edge_demosaic: bool,
    /// V2 only. Estimate transmission from the whole frame for global and masked Dehaze.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spatial_dehaze: bool,
    /// Measure the brightness range when adding haze. Older Adaptive Dehaze
    /// recipes use a fixed display response until the option is re-enabled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scene_haze: bool,
    /// Use the scene's shadow floor for positive Adaptive Dehaze.
    /// A missing flag selects the previous positive display curve.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scene_dehaze: bool,

    /// Base look (`#[serde(default)]` so catalogs predating the field load as
    /// [`Profile::Camera`] without a schema bump).
    #[serde(default)]
    pub profile: Profile,

    /// The scene-linear RGB space for V2 Linear. Earlier edits use sRGB.
    #[serde(default, skip_serializing_if = "WorkingSpace::is_srgb")]
    pub working_space: WorkingSpace,

    /// Apply Custom WB offsets to the selected profile's DNG AsShotWhiteXY neutral.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub profile_xy_white: bool,

    /// Content-addressed local creative XMP look applied on top of a V2 DCP (#587).
    /// Separate from the selected DCP; never substitutes a base profile by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creative_look: Option<crate::dcp::LookId>,

    /// Use Camera default exposure and contrast with a V2 local profile
    /// that does not supply a tone curve. Older edits remain unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dcp_camera_tone: bool,

    /// Map the two extreme channels through Camera tone and interpolate
    /// the middle one. Dormant when the local profile supplies its own curve.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dcp_preserve_hue: bool,

    /// Preserve extended highlights through the look table on new profile
    /// selections. An older edit keeps its original mapping even on repair.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dcp_highlights: bool,

    /// Align the lower boundary of missing and active camera correction
    /// tables. Existing selections keep their earlier signed response.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dcp_camera_boundary: bool,

    /// Process-wide Camera highlight handling selected on a V2 upgrade.
    /// Existing V2 edits can use the same transition via Adaptive tone V5
    /// without changing this choice on reset, paste or profile changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_camera_highlights: bool,

    /// Keep over-white colors continuous in Linear sRGB on new V2 upgrades.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_linear_highlights: bool,

    /// Normalize integer DNG white balance in built-in looks on new V2 edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub normalize_short_neutral: bool,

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
    /// Gentler positive Vibrance on V2 Camera. Omitted on older edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_vibrance: bool,
    /// V2 opt-in for linear-light Saturation and Vibrance (#496). Omitted on older edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linear_color_adjust: bool,
    /// V2 opt-in for applying embedded DNG `OpcodeList2`/`OpcodeList3` lens
    /// distortion, lateral CA, and radial vignetting correction (#633).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dng_lens_correction: bool,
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

    /// V2 opt-in to sharpen before display quantization. Existing edits
    /// continue to use the byte-domain global and local sharpening passes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub float_sharpen: bool,

    /// Round byte-domain sharpening and protect each channel from clipping.
    /// Old edits truncate each output channel to the lower byte.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bounded_sharpen: bool,
    /// Stabilize Color and standard sharpening on low-bit RAWs.
    /// Missing keeps the original edge weights and byte-domain sharpening.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_low_bit_edges: bool,
    /// Apply standard sharpening in sRGB before converting to display, proof or output RGB.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sharpen_before_output: bool,

    /// AI denoise. Missing controls load disabled.
    #[serde(default)]
    pub ai_denoise: AiDenoise,

    /// Detail-panel Color noise reduction, 0..=100. Catalogs predating the
    /// control load at 25, matching the former automatic chroma NR exactly.
    #[serde(default = "default_color_nr")]
    pub color_nr: f32,
    /// The Color filter revision applies to the entire edit, including
    /// Local Noise on all masks. Missing means replay the original V2
    /// filter until a deliberate Color or Local Noise edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protect_color_fringes: bool,
    /// Keep the hue of small lights during Color NR. Older V2 edits opt in
    /// on their next Color or Local Noise change, like fringe protection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preserve_point_colors: bool,
    /// Average signed samples inside the active image for native Color NR.
    /// Missing on older recipes, including earlier Recover fine detail edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_color_guide: bool,
    /// Balance native X-Trans guide samples across an edge. Upgrade only,
    /// since even the default Color amount uses this guide.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub balance_xtrans_guide: bool,
    /// Resolve overlapping Noise masks on the camera samples before
    /// applying local tone and color. Older edits used display blending.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub noise_before_local: bool,
    /// Reconstruct native X-Trans Color at the brightness and position of
    /// each pixel. Missing keeps earlier V2 global and mask edits intact.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub align_xtrans_color: bool,
    /// Limit strong native Color and mask Noise spreading across brightness
    /// boundaries. Only a process upgrade selects this revision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limit_color_spread: bool,
    /// Use continuous Color filtering above the default amount.
    /// Saved V2 recipes retain their choice through all later NR edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_color_steps: bool,
    /// Fade between the two native edge estimates at every Color amount.
    /// Only a process upgrade may change the response at the default Color 25.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_edge_support: bool,
    /// Check broad color casts against nearby samples on the same side of
    /// a brightness edge. Older continuous Color edits opt in on adjustment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limit_edge_tint: bool,
    /// With the other revisions above, V2.1 uses `denoise/color_levels.rs`
    /// instead of the guided filter. V2.0 smooths the halo guard here (#480).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_halo_guard: bool,

    /// V2 protection for small color transitions under Color NR, 0..=100.
    #[serde(
        default = "default_nr_midpoint",
        skip_serializing_if = "is_default_nr_midpoint"
    )]
    pub color_detail: f32,
    /// V2 suppression of broad color mottling, 0..=100.
    #[serde(
        default = "default_nr_midpoint",
        skip_serializing_if = "is_default_nr_midpoint"
    )]
    pub color_smoothness: f32,

    /// Detail-panel Luminance noise reduction, 0..=100. Zero preserves the
    /// pre-control render and is the serde default for older catalogs.
    #[serde(default)]
    pub luma_nr: f32,
    /// Reduce broad shadow noise during strong X-Trans luminance filtering.
    /// Absent on older V2 edits to retain their original reconstruction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_mottling: bool,
    /// Bayer shadow smoothing arrived separately from the X-Trans filter.
    /// Keep both older V2 variants stable until the next Luminance edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_bayer_shadows: bool,
    /// Keep signed Color samples until the native Luminance correction.
    /// Omitted in earlier edits, which clipped before subtracting noise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_luminance: bool,
    /// Match the Luminance preview to edge-aware X-Trans reconstruction.
    /// Missing on earlier V2 settings to keep saved previews stable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub match_xtrans_preview: bool,

    /// V2 fine texture retention, 0..=100. Defaults preserve the original
    /// V2 filter, and are omitted so a V1 round trip keeps its JSON shape.
    #[serde(
        default = "default_nr_midpoint",
        skip_serializing_if = "is_default_nr_midpoint"
    )]
    pub luma_detail: f32,
    /// V2 broad tonal variation retained during luminance NR, 0..=100.
    #[serde(default, skip_serializing_if = "is_default_luma_contrast")]
    pub luma_contrast: f32,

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
            version: SRGB_SCHEMA_VERSION,
            process_version: ProcessVersion::default(),
            v2_minor: V2Minor::default(),
            adaptive_tone: false,
            adaptive_tone_version: AdaptiveToneVersion::default(),
            edge_demosaic: false,
            spatial_dehaze: false,
            scene_haze: false,
            scene_dehaze: false,
            profile: Profile::default(),
            working_space: WorkingSpace::LinearSrgb,
            profile_xy_white: false,
            creative_look: None,
            dcp_camera_tone: false,
            dcp_preserve_hue: false,
            dcp_highlights: false,
            dcp_camera_boundary: false,
            smooth_camera_highlights: false,
            smooth_linear_highlights: false,
            normalize_short_neutral: false,
            white_balance: WhiteBalance::default(),
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            smooth_vibrance: false,
            linear_color_adjust: false,
            dng_lens_correction: false,
            saturation: 0.0,
            dehaze: 0.0,
            color_grade: ColorGrade::default(),
            sharpen: Sharpen::default(),
            float_sharpen: false,
            bounded_sharpen: false,
            smooth_low_bit_edges: false,
            sharpen_before_output: false,
            ai_denoise: AiDenoise::default(),
            color_nr: default_color_nr(),
            protect_color_fringes: false,
            preserve_point_colors: false,
            signed_color_guide: false,
            balance_xtrans_guide: false,
            noise_before_local: false,
            align_xtrans_color: false,
            limit_color_spread: false,
            smooth_color_steps: false,
            smooth_edge_support: false,
            limit_edge_tint: false,
            smooth_halo_guard: false,
            color_detail: default_nr_midpoint(),
            color_smoothness: default_nr_midpoint(),
            luma_nr: 0.0,
            smooth_mottling: false,
            smooth_bayer_shadows: false,
            signed_luminance: false,
            match_xtrans_preview: false,
            luma_detail: default_nr_midpoint(),
            luma_contrast: 0.0,
            crop: None,
            orientation: None,
            masks: Vec::new(),
        }
    }
}

/// Only the Camera profile uses the calibrated positive Vibrance response.
/// A different profile can suspend a saved choice without discarding it.
pub fn supports_smooth_vibrance(edit: &DevelopSettings) -> bool {
    edit.process_version == ProcessVersion::V2 && edit.profile == Profile::Camera
}

/// Reapplying an already enabled option must preserve its saved response.
pub fn set_spatial_dehaze(edit: &mut DevelopSettings, enabled: bool) {
    if edit.process_version == ProcessVersion::V2 && edit.spatial_dehaze != enabled {
        edit.spatial_dehaze = enabled;
        edit.scene_haze = enabled;
        edit.scene_dehaze = enabled;
    }
}

/// A process upgrade or Local Noise edit selects both manual filters
/// and the current order for overlapping masks. Other changes leave
/// the saved choices alone unless they target a specific filter.
pub fn use_current_noise_filters(edit: &mut DevelopSettings) {
    if edit.process_version == ProcessVersion::V2 {
        edit.mark_color_nr_edit();
        edit.mark_luma_nr_edit();
        edit.noise_before_local = true;
    }
}

/// Whether to use the DNG SHORT neutral for a built-in look. Local DCPs
/// independently validate the neutral and have always used its unit scale.
pub fn uses_builtin_short_neutral(edit: &DevelopSettings) -> bool {
    edit.process_version == ProcessVersion::V2
        && edit.normalize_short_neutral
        && !matches!(edit.profile, Profile::Dcp(_))
}

/// Neutral cast correction requires an explicit choice within V2 Adaptive tone.
pub fn uses_fixed_recovery(edit: &DevelopSettings) -> bool {
    edit.uses_adaptive_tone()
        && matches!(
            edit.adaptive_tone_version,
            AdaptiveToneVersion::FixedRecovery
                | AdaptiveToneVersion::FixedRecoveryV8
                | AdaptiveToneVersion::FixedRecoveryV9
                | AdaptiveToneVersion::FixedRecoveryV10
                | AdaptiveToneVersion::FixedRecoveryV11
                | AdaptiveToneVersion::FixedRecoveryV12
                | AdaptiveToneVersion::FixedRecoveryV13
        )
}

/// Run Camera tone in scene light with a black point for each photo.
/// V2.0 maps display values through the Camera curve instead.
pub fn uses_scene_camera_tone(edit: &DevelopSettings) -> bool {
    edit.process_version == ProcessVersion::V2 && edit.dcp_camera_tone && !uses_v2_0(edit)
}

/// Defaults for this photo, including its saved processing revisions.
/// Reset availability and partial resets use the same values as a full reset.
pub fn reset_defaults(edit: &DevelopSettings) -> DevelopSettings {
    let mut defaults = DevelopSettings {
        process_version: edit.process_version,
        v2_minor: edit.v2_minor,
        profile_xy_white: edit.profile_xy_white,
        smooth_camera_highlights: edit.smooth_camera_highlights,
        smooth_linear_highlights: edit.smooth_linear_highlights,
        linear_color_adjust: edit.linear_color_adjust,
        dng_lens_correction: edit.dng_lens_correction,
        normalize_short_neutral: edit.normalize_short_neutral,
        protect_color_fringes: edit.protect_color_fringes,
        preserve_point_colors: edit.preserve_point_colors,
        noise_before_local: edit.noise_before_local,
        signed_color_guide: edit.signed_color_guide,
        balance_xtrans_guide: edit.balance_xtrans_guide,
        align_xtrans_color: edit.align_xtrans_color,
        limit_color_spread: edit.limit_color_spread,
        smooth_color_steps: edit.smooth_color_steps,
        smooth_edge_support: edit.smooth_edge_support,
        limit_edge_tint: edit.limit_edge_tint,
        smooth_halo_guard: edit.smooth_halo_guard,
        smooth_mottling: edit.smooth_mottling,
        smooth_bayer_shadows: edit.smooth_bayer_shadows,
        bounded_sharpen: edit.bounded_sharpen,
        smooth_low_bit_edges: edit.smooth_low_bit_edges,
        sharpen_before_output: edit.sharpen_before_output,
        signed_luminance: edit.signed_luminance,
        match_xtrans_preview: edit.match_xtrans_preview,
        ..DevelopSettings::default()
    };
    use_v2_improvements(&mut defaults);
    defaults
}

impl DevelopSettings {
    pub fn uses_float_sharpen(&self) -> bool {
        self.process_version == ProcessVersion::V2 && self.float_sharpen
    }

    /// A deliberate profile change starts with that profile's own tone.
    /// Re-registering a missing copy of the same profile keeps the edit.
    pub fn set_profile(&mut self, profile: Profile) {
        if self.profile != profile {
            self.profile = profile;
            self.creative_look = None;
            self.dcp_camera_tone = false;
            self.dcp_preserve_hue = false;
            self.dcp_highlights =
                self.process_version == ProcessVersion::V2 && matches!(profile, Profile::Dcp(_));
            self.dcp_camera_boundary = self.dcp_highlights;
            self.set_working_space(WorkingSpace::LinearSrgb);
        }
    }

    pub fn uses_wide_linear(&self) -> bool {
        self.process_version == ProcessVersion::V2
            && self.profile == Profile::Linear
            && self.working_space == WorkingSpace::LinearProPhoto
    }

    /// Return whether the requested space is supported by this edit.
    pub fn set_working_space(&mut self, space: WorkingSpace) -> bool {
        if space == WorkingSpace::LinearProPhoto
            && (self.process_version != ProcessVersion::V2 || self.profile != Profile::Linear)
        {
            return false;
        }
        self.working_space = space;
        self.version = match space {
            WorkingSpace::LinearSrgb => SRGB_SCHEMA_VERSION,
            WorkingSpace::LinearProPhoto => DEVELOP_SCHEMA_VERSION,
        };
        true
    }

    pub fn uses_adaptive_tone(&self) -> bool {
        self.process_version == ProcessVersion::V2 && self.adaptive_tone
    }

    /// New opt-ins use local contrast. Setting an already enabled recipe to
    /// true must leave the saved result alone, including pre-versioned edits.
    pub fn set_adaptive_tone(&mut self, enabled: bool) {
        if !enabled {
            self.adaptive_tone = false;
            self.adaptive_tone_version = AdaptiveToneVersion::Global;
        } else if !self.adaptive_tone && self.process_version == ProcessVersion::V2 {
            self.adaptive_tone = true;
            self.adaptive_tone_version = AdaptiveToneVersion::LocalContrastV13;
        }
    }

    pub fn uses_local_tone(&self) -> bool {
        self.uses_adaptive_tone() && self.adaptive_tone_version != AdaptiveToneVersion::Global
    }

    /// Return true for supported requests, including reapplying the same state.
    /// Never upgrade an earlier saved tone revision as a side effect.
    pub fn set_fixed_recovery(&mut self, enabled: bool) -> bool {
        use AdaptiveToneVersion::{
            FixedRecovery, FixedRecoveryV10, FixedRecoveryV11, FixedRecoveryV12, FixedRecoveryV13,
            FixedRecoveryV8, FixedRecoveryV9, LocalContrastV10, LocalContrastV11, LocalContrastV12,
            LocalContrastV13, LocalContrastV7, LocalContrastV8, LocalContrastV9,
        };
        if !self.uses_adaptive_tone() {
            return false;
        }
        let (normal, fixed) = match self.adaptive_tone_version {
            LocalContrastV7 | FixedRecovery => (LocalContrastV7, FixedRecovery),
            LocalContrastV8 | FixedRecoveryV8 => (LocalContrastV8, FixedRecoveryV8),
            LocalContrastV9 | FixedRecoveryV9 => (LocalContrastV9, FixedRecoveryV9),
            LocalContrastV10 | FixedRecoveryV10 => (LocalContrastV10, FixedRecoveryV10),
            LocalContrastV11 | FixedRecoveryV11 => (LocalContrastV11, FixedRecoveryV11),
            LocalContrastV12 | FixedRecoveryV12 => (LocalContrastV12, FixedRecoveryV12),
            LocalContrastV13 | FixedRecoveryV13 => (LocalContrastV13, FixedRecoveryV13),
            _ => return false,
        };
        self.adaptive_tone_version = if enabled { fixed } else { normal };
        true
    }

    pub fn uses_edge_demosaic(&self) -> bool {
        self.process_version == ProcessVersion::V2
            && self.edge_demosaic
            && !self.ai_denoise.requested()
    }

    /// An explicit reconstruction change selects its current Color guide and Fit preview.
    /// Reapplying the saved state must leave its rendering alone.
    pub fn set_edge_demosaic(&mut self, enabled: bool) {
        if self.process_version == ProcessVersion::V2 && self.edge_demosaic != enabled {
            self.edge_demosaic = enabled;
            self.signed_color_guide = true;
            self.align_xtrans_color = true;
            self.match_xtrans_preview = true;
        }
    }

    pub fn uses_spatial_dehaze(&self) -> bool {
        self.process_version == ProcessVersion::V2 && self.spatial_dehaze
    }

    /// Explicit opt-in. Callers should commit the resulting edit once through
    /// their normal history path so undo can restore the previous process.
    pub fn upgrade_process(&mut self) -> bool {
        match self.process_version {
            ProcessVersion::V1 => {
                self.process_version = ProcessVersion::V2;
                self.v2_minor = V2Minor::LATEST;
                self.profile_xy_white = true;
                self.smooth_camera_highlights = true;
                self.smooth_linear_highlights = true;
                self.linear_color_adjust = true;
                self.dng_lens_correction = true;
                self.normalize_short_neutral = true;
                self.bounded_sharpen = true;
                self.smooth_low_bit_edges = true;
                self.sharpen_before_output = true;
                self.limit_color_spread = true;
                self.smooth_color_steps = true;
                self.smooth_edge_support = true;
                self.balance_xtrans_guide = true;
                use_current_noise_filters(self);
                use_v2_improvements(self);
                true
            }
            ProcessVersion::V2 => false,
        }
    }

    /// True when no adjustment has been made. Choosing V2 is not one.
    pub fn is_identity(&self) -> bool {
        *self == DevelopSettings::default()
            || self.process_version == ProcessVersion::V2 && *self == reset_defaults(self)
    }

    /// Reset the adjustments without reverting the selected rendering process.
    pub fn reset(&mut self) {
        *self = reset_defaults(self);
    }

    /// A new Color or mask Noise adjustment selects the current filter
    /// once for both global and local passes. Other edits keep their pixels.
    pub fn mark_color_nr_edit(&mut self) {
        if self.process_version == ProcessVersion::V2 {
            if self.smooth_color_steps {
                self.limit_edge_tint = true;
                if self.smooth_edge_support {
                    self.smooth_halo_guard = true;
                }
            }
            self.protect_color_fringes = true;
            self.preserve_point_colors = true;
            self.align_xtrans_color = true;
            self.signed_color_guide = true;
        }
    }

    /// A Luminance or local Noise edit selects the current shadow filter
    /// for this version. Color edits alone keep the prior luminance path.
    pub fn mark_luma_nr_edit(&mut self) {
        if self.process_version == ProcessVersion::V2 {
            self.smooth_mottling = true;
            self.smooth_bayer_shadows = true;
            self.signed_luminance = true;
            self.match_xtrans_preview = true;
        }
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
            "ai_denoise_amount" => self.ai_denoise.set_amount(v),
            "color_nr" => self.color_nr = v,
            "color_detail" if self.process_version == ProcessVersion::V2 => self.color_detail = v,
            "color_smoothness" if self.process_version == ProcessVersion::V2 => {
                self.color_smoothness = v
            }
            "luma_nr" => self.luma_nr = v,
            "luma_detail" if self.process_version == ProcessVersion::V2 => self.luma_detail = v,
            "luma_contrast" if self.process_version == ProcessVersion::V2 => self.luma_contrast = v,
            "temperature" => self.white_balance = self.white_balance.with_temperature(v),
            "tint" => self.white_balance = self.white_balance.with_tint(v),
            _ => return false,
        }
        if matches!(name, "color_nr" | "color_detail" | "color_smoothness") {
            self.mark_color_nr_edit();
        } else if matches!(name, "luma_nr" | "luma_detail" | "luma_contrast") {
            self.mark_luma_nr_edit();
        }
        true
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        check_render_options(self)?;
        serde_json::to_string(self)
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        let mut d: DevelopSettings = serde_json::from_str(s)?;
        check_render_options(&d)?;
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

fn check_render_options(edit: &DevelopSettings) -> Result<(), serde_json::Error> {
    if !edit.working_space.is_srgb() && !edit.uses_wide_linear() {
        return Err(serde::de::Error::custom(
            "ProPhoto requires the Linear profile on V2",
        ));
    }
    if edit.uses_wide_linear() && edit.version != DEVELOP_SCHEMA_VERSION {
        return Err(serde::de::Error::custom(
            "ProPhoto requires develop settings schema 2",
        ));
    }
    if !edit.adaptive_tone_version.is_global() && !edit.uses_adaptive_tone() {
        return Err(serde::de::Error::custom(
            "Local contrast requires Adaptive tone on V2",
        ));
    }
    if matches!(edit.profile, Profile::Dcp(_)) && edit.process_version != ProcessVersion::V2 {
        return Err(serde::de::Error::custom(
            "A local camera profile requires V2",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "develop_tests.rs"]
mod tests;
