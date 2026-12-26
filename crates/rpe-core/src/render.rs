//! Render pipeline: turns a decoded RAW mosaic + [`DevelopSettings`] into a
//! viewable sRGB image. The stages, in order:
//!
//!   1. **Levels normalize** — subtract per-channel black, scale to white level.
//!   2. **White balance** — apply as-shot (or custom) multipliers.
//!   3. **Demosaic** — interpolate full RGB from the sensor mosaic.
//!      V2 Recover fine detail uses edge-aware reconstruction for Bayer
//!      and X-Trans at every settled resolution.
//!   4. **Noise reduction** — full-resolution Color/Luminance Detail controls
//!      applied in camera space. The native head retains full-roi
//!      quarter-resolution planes; the tail resolves amounts and optional
//!      stronger filtering before both range/auto-mask masks and final output.
//!   5. **Color space** — camera-native RGB → the chosen working primaries.
//!   6. **Camera profile** — the base look applied on every render: a baseline
//!      exposure (linear) plus a medium-contrast base tone curve, so a default
//!      render reads like a camera-matched image instead of a flat scene-linear
//!      one. The user's tonal sliders sit on top of this as deltas.
//!   7. **Tone** — exposure (linear), then a parametric tone curve
//!      (contrast / highlights / shadows / whites / blacks) composed onto the
//!      base curve in a single LUT.
//!   8. **Color** — vibrance / saturation (chroma scaled around luma).
//!      Local-adjustment masks apply here too: each mask's coverage lerps the
//!      pixel toward its locally adjusted value (same tone/color math, scoped
//!      by the rasterized coverage — see the [`crate::mask`] module).
//!   9. **Color Grading** — shadow/midtone/highlight/global chroma and
//!      luminance wheels, with blending and balance.
//!  10. **Output** — sRGB gamma encode to 8-bit RGBA.
//!  11. **Sharpen** — the Detail panel: a luma-only unsharp mask on the
//!      display-referred RGBA, with soft-knee halo compression (detail) and an
//!      edge mask (masking). On by default (Lightroom capture-sharpening
//!      parity); its radius is in full-res pixels, so downsampled previews
//!      show it proportionally softer.
//!  12. **Crop/geometry** — orientation (EXIF + user override), straighten, and
//!      crop on the gamma-encoded RGBA; a no-op at default settings.
//!
//! The default tone and color adjustments use display sRGB. V2 Linear can
//! instead carry signed linear ProPhoto through global and masked edits
//! until the display conversion before grading.
//!
//! [`build_plan`] still reports the ordered stages and their status so the
//! architecture stays introspectable, and a luminance [`Histogram`] is computed
//! from the source mosaic. The [`Renderer`] trait is the seam a future GPU
//! backend plugs into.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::calibration::{Calibration, MonotoneSpline, BASE_CURVE_XS};
use crate::color;
use crate::denoise;
use crate::develop::{
    ColorGrade, DevelopSettings, GradeWheel, Mask, ProcessVersion, Profile, WhiteBalance,
};
use crate::error::{CoreError, Result};
use crate::mask::{rasterize_coverage, rasterize_with_range, CoverageFrame, FrameSpace};
use crate::raw::DecodedRaw;

mod camera_white;
mod chroma;
pub use chroma::render_chroma_working;
mod blend_cache;
mod color_adjust;
pub mod demosaic;
mod float_sharpen;
mod xtrans_guide;

// Sensor codes matter here. A 10- or 12-bit mosaic may be stored in
// a 16-bit container. Never infer a coarse sensor from a missing level.
fn smooth_low_bit_edges(settings: &DevelopSettings, raw: &DecodedRaw) -> bool {
    settings.process_version == ProcessVersion::V2
        && settings.smooth_low_bit_edges
        && (1..=4096).contains(&raw.metadata.white_level)
}

mod haze;
pub mod highlight_recovery;
mod linear;
mod linear_white;
mod luma_candidate;
mod manual;
mod mask_preview;
mod recovery_grid;
use manual::ManualNr;
pub use mask_preview::{render_mask_preview, MaskPreview};
mod output;
mod profile_tone;
mod scene_black;
pub use output::OutputTransform;
pub use viewport::render_preview_pair;
pub mod preview_nr;
mod scene_mapping;
pub mod scene_tone;
pub mod viewport;
pub mod wide;
pub use luma_candidate::{render_luma_candidate, render_luma_working};

/// Cheap cooperative-cancel check: `true` once the (optional) flag is tripped.
#[inline]
fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

/// Ordered stages of the develop pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderStage {
    Decode,
    LevelsNormalize,
    WhiteBalance,
    Demosaic,
    NoiseReduction,
    ColorSpaceTransform,
    CameraProfile,
    ToneAndContrast,
    ColorAdjustments,
    ColorGrading,
    Sharpen,
    CropAndGeometry,
    Output,
}

impl RenderStage {
    /// The canonical pipeline order.
    pub fn pipeline() -> &'static [RenderStage] {
        use RenderStage::*;
        &[
            Decode,
            LevelsNormalize,
            WhiteBalance,
            Demosaic,
            NoiseReduction,
            ColorSpaceTransform,
            CameraProfile,
            ToneAndContrast,
            ColorAdjustments,
            ColorGrading,
            Sharpen,
            CropAndGeometry,
            Output,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageStatus {
    /// Produces real output today.
    Implemented,
    /// Defined as an extension point; not yet doing pixel work.
    Planned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderStep {
    pub stage: RenderStage,
    pub status: StageStatus,
    /// What this stage does / will do, optionally reflecting current settings.
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderPlan {
    pub steps: Vec<RenderStep>,
}

/// A simple luminance histogram over the raw mosaic samples, normalized against
/// the sensor's white level.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Histogram {
    pub bins: Vec<u32>,
    pub total_samples: u64,
}

impl Histogram {
    /// Build from raw samples, mapping [0, white_level] into `bin_count` buckets.
    pub fn from_samples(samples: &[u16], white_level: u32, bin_count: usize) -> Histogram {
        let bin_count = bin_count.max(1);
        let mut bins = vec![0u32; bin_count];
        let scale = white_level.max(1) as f64;
        for &s in samples {
            let mut idx = ((s as f64 / scale) * bin_count as f64) as usize;
            if idx >= bin_count {
                idx = bin_count - 1;
            }
            bins[idx] += 1;
        }
        Histogram {
            bins,
            total_samples: samples.len() as u64,
        }
    }

    /// Index of the most populated bin (the dominant tone).
    pub fn peak_bin(&self) -> usize {
        self.bins
            .iter()
            .enumerate()
            .max_by_key(|(_, &c)| c)
            .map(|(i, _)| i)
            .unwrap_or(0)
    }
}

/// A developed image as a tightly-packed RGBA8 buffer — the pipeline's viewable
/// product, consumed by the develop preview / export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedImage {
    pub width: usize,
    pub height: usize,
    /// `width * height * 4` bytes, row-major RGBA. Encoded sRGB unless
    /// an explicit output transform selected a different device encoding.
    pub rgba: Vec<u8>,
}

/// Exact mask coverage aligned to the final developed frame.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedMaskCoverage {
    pub width: usize,
    pub height: usize,
    /// Effective mask coverage after mask opacity, row-major in `0..=1`.
    pub coverage: Vec<f32>,
}

impl RenderedImage {
    /// Per-channel + luma histogram over the **displayed** pixels, `bins` buckets
    /// spanning the 0..=255 output range. Because it reads the final RGBA the user
    /// sees, it reflects every develop edit — unlike [`Histogram`], which is over
    /// the raw mosaic. Alpha is ignored.
    pub fn histogram(&self, bins: usize) -> RgbHistogram {
        let bins = bins.max(1);
        let mut h = RgbHistogram {
            r: vec![0; bins],
            g: vec![0; bins],
            b: vec![0; bins],
            luma: vec![0; bins],
        };
        let idx = |v: u8| (v as usize * bins / 256).min(bins - 1);
        for px in self.rgba.chunks_exact(4) {
            h.r[idx(px[0])] += 1;
            h.g[idx(px[1])] += 1;
            h.b[idx(px[2])] += 1;
            // Rec.709 luma on display values (matches how editors draw the luma
            // curve — over gamma-encoded output, not linear light).
            let y = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
            h.luma[idx(y.round().clamp(0.0, 255.0) as u8)] += 1;
        }
        h
    }

    /// Which channels clip to the extreme (byte 0 or byte 255) *anywhere* in the
    /// image, independently per end. Unlike [`Self::histogram`] this reports
    /// per-pixel channel co-occurrence at the clip boundary (e.g. "R and B clip
    /// high together on some pixel"), which an independent per-channel histogram
    /// cannot express — it only tells you a channel clips *somewhere*, not which
    /// other channels clip on the *same* pixel. Alpha is ignored.
    pub fn clip_summary(&self) -> ClipSummary {
        let mut high_channels = 0u8;
        let mut low_channels = 0u8;
        for px in self.rgba.chunks_exact(4) {
            high_channels |= channel_mask(px, 255);
            low_channels |= channel_mask(px, 0);
        }
        ClipSummary {
            high_channels,
            low_channels,
        }
    }

    /// Build a same-size RGBA overlay marking clipped pixels: transparent where
    /// nothing clips (per the requested `modes`), tinted+opaque-ish where a pixel
    /// hits the clipped extreme on at least one channel. Meant to be composited
    /// (alpha blended) on top of the source image it was derived from, not
    /// displayed standalone. See [`HIGH_CLIP_COLORS`] / [`LOW_CLIP_COLORS`] for
    /// the bitmask -> tint mapping and [`CLIP_OVERLAY_ALPHA`] for the opacity.
    pub fn clipping_overlay(&self, modes: ClipModes) -> RenderedImage {
        RenderedImage {
            width: self.width,
            height: self.height,
            rgba: clipping_overlay_rgba(&self.rgba, modes),
        }
    }
}

/// [`RenderedImage::clipping_overlay`]'s pixel loop, over a borrowed RGBA
/// buffer rather than an owned [`RenderedImage`].
///
/// Split out so a caller that only *borrows* the source pixels — the GUI's
/// per-frame clipping overlay, which reads the live preview buffer while
/// mutating its own texture cache — can classify them without first copying
/// the buffer into a `RenderedImage` it does not otherwise need. That copy was
/// ~7 MB per frame.
pub fn clipping_overlay_rgba(src_rgba: &[u8], modes: ClipModes) -> Vec<u8> {
    let mut rgba = vec![0u8; src_rgba.len()];
    for (src, dst) in src_rgba.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        let high = channel_mask(src, 255);
        let low = channel_mask(src, 0);
        let color = if modes.highlight && high != 0 {
            Some(HIGH_CLIP_COLORS[(high - 1) as usize])
        } else if modes.shadow && low != 0 {
            Some(LOW_CLIP_COLORS[(low - 1) as usize])
        } else {
            None
        };
        if let Some([r, g, b]) = color {
            dst[0] = r;
            dst[1] = g;
            dst[2] = b;
            dst[3] = (255.0 * CLIP_OVERLAY_ALPHA).round() as u8;
        }
        // else: leave fully transparent (all zeros).
    }
    rgba
}

/// Bitmask of which channels of `px` (RGBA bytes) equal `extreme` (0 or 255).
/// Bit 2 = R, bit 1 = G, bit 0 = B.
fn channel_mask(px: &[u8], extreme: u8) -> u8 {
    let mut mask = 0u8;
    if px[0] == extreme {
        mask |= 0b100;
    }
    if px[1] == extreme {
        mask |= 0b010;
    }
    if px[2] == extreme {
        mask |= 0b001;
    }
    mask
}

/// Which clip overlays are active. Independent toggles: both can be on, off, or
/// either alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClipModes {
    pub highlight: bool,
    pub shadow: bool,
}

/// Which channels clip at each end, OR'd across every pixel in the image (i.e.
/// "does this channel clip *anywhere*", not a per-pixel table). Bit 2 = R,
/// bit 1 = G, bit 0 = B. Suitable for coloring a passive histogram clip
/// indicator; not sufficient to reconstruct [`RenderedImage::clipping_overlay`]
/// (which needs per-pixel co-occurrence).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClipSummary {
    pub high_channels: u8,
    pub low_channels: u8,
}

/// Opacity applied to clip-overlay tint pixels when composited over the source
/// image. Deliberately separate from the mask-coverage overlay's own alpha
/// constant (in `rpe-gui`) so tuning one never moves the other.
pub const CLIP_OVERLAY_ALPHA: f32 = 0.65;

/// Highlight-clip (byte == 255) tint by channel bitmask, indexed `[mask - 1]`
/// for `mask` in `1..=7` (bit 2 = R, bit 1 = G, bit 0 = B). Single-channel
/// clips tint toward that channel's complement (the two intact channels), so
/// e.g. a clipped-red highlight (G+B intact) reads as cyan, not red. Two-channel
/// clips tint toward the remaining intact channel. Full (all three) clip is
/// solid red — the classic "blown highlights" warning color; the G+B partial
/// case is nudged off pure red (to `[255, 64, 0]`, red-orange) so it stays
/// visually distinct from the full-blowout color it would otherwise share.
pub const HIGH_CLIP_COLORS: [[u8; 3]; 7] = [
    [255, 255, 0], // 0b001 B only  (R+G intact) -> yellow
    [255, 0, 255], // 0b010 G only  (R+B intact) -> magenta
    [255, 64, 0],  // 0b011 G+B     (R intact)   -> red-orange (red-leaning, distinct from full red)
    [0, 255, 255], // 0b100 R only  (G+B intact) -> cyan
    [0, 255, 0],   // 0b101 R+B     (G intact)   -> green-leaning
    [0, 0, 255],   // 0b110 R+G     (B intact)   -> blue-leaning
    [255, 0, 0],   // 0b111 R+G+B                -> solid red (full blowout)
];

/// Shadow-clip (byte == 0) tint by channel bitmask, indexed `[mask - 1]` for
/// `mask` in `1..=7` (bit 2 = R, bit 1 = G, bit 0 = B). Same complement logic
/// as [`HIGH_CLIP_COLORS`] for partial clips; full (all three) clip is solid
/// blue — the classic "crushed shadows" warning color. The R+G partial case is
/// nudged off pure blue (to `[0, 64, 255]`) so it stays visually distinct from
/// the full-crush color it would otherwise share.
pub const LOW_CLIP_COLORS: [[u8; 3]; 7] = [
    [255, 255, 0], // 0b001 B only  (R+G intact) -> yellow
    [255, 0, 255], // 0b010 G only  (R+B intact) -> magenta
    [255, 0, 0],   // 0b011 G+B     (R intact)   -> red-leaning
    [0, 255, 255], // 0b100 R only  (G+B intact) -> cyan
    [0, 255, 0],   // 0b101 R+B     (G intact)   -> green-leaning
    [0, 64, 255],  // 0b110 R+G     (B intact)   -> blue-leaning, distinct from full blue
    [0, 0, 255],   // 0b111 R+G+B                -> solid blue (full crush)
];

/// A per-channel + luma histogram over a **developed (display-referred)** image,
/// i.e. computed from the final RGBA — so it shows the effect of every edit.
/// Produced by [`RenderedImage::histogram`]. Each `Vec` has the same bin count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbHistogram {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub luma: Vec<u32>,
}

impl RgbHistogram {
    /// Largest count across the R/G/B channels — the scale for channel curves.
    pub fn rgb_peak(&self) -> u32 {
        self.r
            .iter()
            .chain(&self.g)
            .chain(&self.b)
            .copied()
            .max()
            .unwrap_or(0)
    }

    /// Largest luma-channel count.
    pub fn luma_peak(&self) -> u32 {
        self.luma.iter().copied().max().unwrap_or(0)
    }
}

/// Output of a render: the developed image (carrying its own dimensions), the
/// stage plan, and the source-data histogram.
#[derive(Debug, Clone)]
pub struct RenderOutput {
    pub image: RenderedImage,
    pub plan: RenderPlan,
    pub histogram: Histogram,
}

/// Demosaiced linear camera RGB before white balance, exposure and tone.
/// Cache per asset, resolution, region and reconstruction choice. Use
/// [`WorkingImage::matches_demosaic`] when reusing a head across edits.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkingImage {
    pub width: usize,
    pub height: usize,
    demosaic: demosaic::Head,
    /// The downsample this head was demosaiced at. Resolution-dependent
    /// passes (sharpening) scale by this rather than inferring it from
    /// `width` — a region render's width says nothing about its resolution.
    downsample: usize,
    /// Whole-frame working dims at this downsample — what a region-less
    /// render of the same params produces. With `origin`, this places the
    /// buffer on the whole-frame grid so mask coverage lands identically in
    /// region and whole-frame renders.
    full_dims: (usize, usize),
    /// This buffer's offset within the whole-frame working grid, in this
    /// render's (downsampled) pixels; (0, 0) for whole-frame renders.
    origin: (f32, f32),
    /// `width * height` linear camera-RGB triples, row-major (pre white-balance).
    cam: Vec<[f32; 3]>,
    /// Whole-ROI, pre-edit scene measurements shared across slider drags.
    /// Computed on the sensor grid, independent of this head's region or scale.
    highlight_cache: scene_mapping::Cache,
    // One whole-sensor Dehaze measurement for the last display transform.
    haze_cache: haze::Cache,
    /// At most one reusable pyramid for V2 preview NR. The source camera
    /// buffer and all edit-dependent blends stay separate.
    preview_filter: preview_nr::Cache,
    /// Full-roi quarter-resolution denoise planes for full-resolution heads.
    /// Amount-dependent filtering/application remains in the tail.
    denoise: Option<denoise::DenoisePlanes>,
    /// Optional full-resolution AI denoise plate, injected by the caller
    /// after the expensive head is cached.
    ai_plate: Option<AiPlate>,
}

impl WorkingImage {
    /// Read-only access to the linear camera-RGB head for auxiliary passes
    /// such as AI denoise plate generation. Edge-aware heads retain signed
    /// samples around black until filtering. AI uses the standard head.
    pub fn camera_rgb(&self) -> &[[f32; 3]] {
        &self.cam
    }

    /// Native guide buffers held by this head in bytes, including the
    /// optional stronger Color pair. Excludes temporary and in-flight data.
    pub fn native_guide_bytes(&self) -> usize {
        self.denoise
            .as_ref()
            .map_or(0, denoise::DenoisePlanes::retained_bytes)
    }
}

/// A cached, edit-invariant full-resolution linear camera-RGB denoise plate.
/// Values are quantized only to keep the cache compact and deterministic.
#[derive(Debug, Clone, PartialEq)]
pub struct AiPlate {
    pub width: usize,
    pub height: usize,
    pub rgb: std::sync::Arc<Vec<[u16; 3]>>,
}

impl AiPlate {
    pub fn new(width: usize, height: usize, rgb: Vec<[u16; 3]>) -> Option<Self> {
        (rgb.len() == width.saturating_mul(height)).then_some(Self {
            width,
            height,
            rgb: std::sync::Arc::new(rgb),
        })
    }

    #[inline]
    fn sample(&self, x: usize, y: usize) -> [f32; 3] {
        let x = x.min(self.width.saturating_sub(1));
        let y = y.min(self.height.saturating_sub(1));
        self.rgb[y * self.width + x].map(|value| value as f32 / 65535.0)
    }
}

/// A `downsample` of 1 preserves sensor resolution. At coarser scales
/// the standard path averages mosaic blocks and V2 Recover fine detail
/// averages reconstructed camera RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderParams {
    pub downsample: usize,
    /// Develop only this `(x, y, w, h)` sub-rectangle of the rendered area
    /// (sensor pixels, relative to the roi origin, **before** orientation and
    /// crop geometry). A full-res 512px crop renders in milliseconds where the
    /// whole 50MP frame takes seconds — this is what makes per-crop metrics
    /// (`micro`) and their fitting loops affordable. Clamped to the roi;
    /// `None` renders everything.
    pub region: Option<(usize, usize, usize, usize)>,
}

impl Default for RenderParams {
    fn default() -> Self {
        RenderParams {
            downsample: 1,
            region: None,
        }
    }
}

impl RenderParams {
    /// Full-resolution render.
    pub fn full() -> Self {
        RenderParams::default()
    }

    /// Pick a downsample factor so the rendered image fits within `max_dim` on
    /// its longer side — for an interactive preview that needn't be full-res.
    pub fn for_max_dim(raw: &DecodedRaw, max_dim: usize) -> Self {
        let (_, _, w, h) = roi(raw);
        let longest = w.max(h);
        let downsample = if max_dim == 0 {
            1
        } else {
            longest.div_ceil(max_dim).max(1)
        };
        RenderParams {
            downsample,
            ..Default::default()
        }
    }

    /// Full-resolution render of one sub-rectangle (see [`Self::region`]).
    pub fn for_region(x: usize, y: usize, w: usize, h: usize) -> Self {
        RenderParams {
            region: Some((x, y, w, h)),
            ..Default::default()
        }
    }
}

/// The backend seam. A real CPU/GPU renderer implements this.
pub trait Renderer {
    fn render(
        &self,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        params: &RenderParams,
    ) -> Result<RenderOutput>;
}

/// Reference CPU renderer: a straightforward, parallelized scanline pipeline.
pub struct CpuRenderer {
    pub histogram_bins: usize,
    /// Verified local profile for this decoded RAW. Ignored for built-in looks.
    pub dcp: Option<std::sync::Arc<crate::dcp::ResolvedProfile>>,
    /// Verified local creative XMP look for a V2 DCP edit. Ignored otherwise.
    pub creative_look: Option<std::sync::Arc<crate::dcp::ResolvedLook>>,
    /// The look/slider-response constants the pipeline renders with. The
    /// default is the committed Lightroom-parity fit; only the calibration
    /// fitter (`examples/calibrate.rs`) supplies anything else.
    pub calibration: Calibration,
}

impl Default for CpuRenderer {
    fn default() -> Self {
        CpuRenderer {
            histogram_bins: 256,
            dcp: None,
            creative_look: None,
            calibration: Calibration::default(),
        }
    }
}

impl CpuRenderer {
    /// Build a standard [`WorkingImage`] for AI input or unmodified mosaics at
    /// `params`' resolution into normalized linear camera RGB. This is the
    /// expensive stage (it touches every photosite), so callers cache the result
    /// per asset and render parameters. For editing, use
    /// [`Self::working_image_for_settings`]. `cancel` (if set and
    /// tripped) abandons the work and returns `None`.
    pub fn working_image(
        &self,
        raw: &DecodedRaw,
        params: &RenderParams,
        cancel: Option<&AtomicBool>,
    ) -> Option<WorkingImage> {
        build_working::<false>(
            raw,
            params,
            cancel,
            &self.calibration,
            demosaic::GuideSampling::Legacy,
            None,
            &mut None,
        )
    }

    /// Attach or replace the cached AI plate without rebuilding the RAW head.
    /// The plate must match the working image dimensions.
    pub fn set_ai_plate(&self, working: &mut WorkingImage, plate: Option<AiPlate>) -> bool {
        if plate
            .as_ref()
            .is_some_and(|plate| (plate.width, plate.height) != (working.width, working.height))
        {
            return false;
        }
        working.ai_plate = plate;
        true
    }

    /// Develop a cached [`WorkingImage`] into the viewable sRGB image: white
    /// balance, exposure, color-space, base profile, tone, color, then geometry.
    /// This is the settings-dependent *tail* re-run on every edit. Pass the
    /// original RAW. Adaptive tone reads its samples on first use and caches
    /// the analysis on this head. Cancellation abandons the render.
    /// Unavailable profiles return None. Use [`Self::render_working_checked`] to report errors.
    pub fn render_working(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedImage> {
        self.render_working_checked(working, raw, settings, cancel)
            .ok()
            .flatten()
    }

    /// Cached preview with profile errors distinguished from cancellation.
    pub fn render_working_checked(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<RenderedImage>> {
        self.render_working_with_output(working, raw, settings, None, cancel)
    }

    /// Render a cached head, converting only final photo rows. Mask data and
    /// coverage, sharpening overlays and the original head stay unchanged.
    pub fn render_working_with_output(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        output: Option<&OutputTransform<'_>>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<RenderedImage>> {
        let pipeline = DisplayPipeline::new(raw, settings, self)?;
        let Some(head) = demosaic::matching(self, working, raw, settings, cancel) else {
            return Ok(None);
        };
        develop_working(&head, raw, settings, &pipeline, None, output, cancel)
    }

    /// Render the sharpening **edge-mask visualization** instead of the photo:
    /// white where sharpening applies at these settings, black where the
    /// masking threshold suppresses it (Lightroom's alt-drag Masking overlay).
    /// All-white at masking 0; all-black at amount 0 (nothing is sharpened).
    /// Geometry (orientation/crop) is applied so the overlay registers with
    /// the normal preview. `cancel` semantics match [`Self::render_working`].
    pub fn render_sharpen_mask(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedImage> {
        let pipeline = DisplayPipeline::new(raw, settings, self).ok()?;
        let head = demosaic::matching(self, working, raw, settings, cancel)?;
        let working = head.as_ref();
        let mask = develop_display(
            working,
            raw,
            settings,
            &pipeline,
            true,
            Default::default(),
            cancel,
        )
        .ok()??;
        Some(apply_geometry(mask, raw.metadata.orientation, settings))
    }

    /// Render one mask's exact effective coverage against the cached working
    /// image. Pixel-dependent Auto Mask and range refinements use the same
    /// current pre-local display values as the photo render; geometry is then
    /// applied so the scalar result aligns with the final preview.
    ///
    /// `None` signals cancellation or an unavailable profile. Callers validate any selected mask
    /// index before passing `mask`.
    pub fn render_mask_coverage(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        mask: &Mask,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedMaskCoverage> {
        let plane = mask_preview::coverage(self, working, raw, settings, mask, cancel)?;
        Some(apply_mask_geometry(
            plane,
            raw.metadata.orientation,
            settings,
        ))
    }
}

impl Renderer for CpuRenderer {
    fn render(
        &self,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        params: &RenderParams,
    ) -> Result<RenderOutput> {
        self.render_with_ai_plate(raw, settings, params, None)
    }
}

impl CpuRenderer {
    /// One-shot render with an optional cached AI denoise plate. The plate is
    /// deliberately supplied by the caller so the core crate remains model
    /// and runtime independent (GUI/CLI own loading and caching).
    pub fn render_with_ai_plate(
        &self,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        params: &RenderParams,
        plate: Option<AiPlate>,
    ) -> Result<RenderOutput> {
        self.render_with_output(raw, settings, params, plate, None)
    }

    /// Apply a prepared output conversion immediately before quantization.
    /// The caller owns tagging the result with the matching device profile.
    pub fn render_with_output(
        &self,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        params: &RenderParams,
        plate: Option<AiPlate>,
        output: Option<&OutputTransform<'_>>,
    ) -> Result<RenderOutput> {
        // The interactive path splits this into a cached head + per-edit tail;
        // here (one-shot / export) we just run both back to back, so the output
        // is byte-identical to rendering in a single fused pass. `None` is
        // unreachable without a cancel token.
        //
        // Spatial passes read a neighborhood, so a region render pads the
        // requested rect by their support and trims after the passes —
        // keeping region output pixel-identical to the same rect of a
        // whole-frame render. The pad decision lives here (not in
        // build_working) because the display settings control the pad, while
        // the cached head depends only on resolution, region and reconstruction.
        let pipeline = DisplayPipeline::new(raw, settings, self)?;
        let (params, trim) = padded_region(raw, settings, params);
        let mut working = self
            .working_image_for_settings(raw, &params, settings, None)
            .expect("uncancelled render");
        if plate.is_some() && !self.set_ai_plate(&mut working, plate) {
            return Err(CoreError::Decode(
                "AI denoise plate dimensions do not match render".into(),
            ));
        }
        let image = develop_working(&working, raw, settings, &pipeline, trim, output, None)?
            .expect("uncancelled render");
        let histogram =
            Histogram::from_samples(&raw.samples, raw.metadata.white_level, self.histogram_bins);
        Ok(RenderOutput {
            image,
            plan: build_plan(settings, &self.calibration),
            histogram,
        })
    }
}

/// Expand a sensor region for all spatial passes. Trim in sensor order,
/// after sharpening and before orientation. Shared by one-shot and cached
/// viewport renders so new filters cannot drift between the two.
fn padded_region(
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    params: &RenderParams,
) -> (RenderParams, Option<viewport::Window>) {
    let pad = spatial_support(raw, settings, params.downsample);
    match params.region {
        Some((rx, ry, w, h)) if pad > 0 => {
            let ds = params.downsample.max(1);
            // Pad backward by whole output pixels (multiples of ds) so the
            // padded render's downsample grid stays aligned with the
            // unpadded one; the forward pad needs no such care (trim cuts
            // whatever it adds).
            let back_x = rx.min(pad * ds) / ds * ds;
            let back_y = ry.min(pad * ds) / ds * ds;
            let padded = RenderParams {
                downsample: params.downsample,
                region: Some((
                    rx - back_x,
                    ry - back_y,
                    w + back_x + pad * ds,
                    h + back_y + pad * ds,
                )),
            };
            // Trim in output pixels: skip the back-pad, keep the extent
            // the unpadded render would have produced.
            let (_, _, roi_w, roi_h) = roi(raw);
            let (_, _, rw, rh) = clamp_region(roi_w, roi_h, rx, ry, w, h);
            let out_w = (rw / ds).max(1);
            let out_h = (rh / ds).max(1);
            (padded, Some((back_x / ds, back_y / ds, out_w, out_h)))
        }
        _ => (*params, None),
    }
}

/// The sensor rectangle `(x, y, w, h)` to render: the camera's recommended
/// crop when the decoder reported one (what in-camera JPEGs and Lightroom
/// show — e.g. 8640×5760 on a sensor whose active area is 8672×5784), else
/// the valid active area, else the full mosaic.
fn roi(raw: &DecodedRaw) -> (usize, usize, usize, usize) {
    [raw.metadata.crop_area, raw.metadata.active_area]
        .into_iter()
        .flatten()
        .find(|&[x, y, w, h]| {
            w > 0 && h > 0 && (x + w) as usize <= raw.width && (y + h) as usize <= raw.height
        })
        .map(|[x, y, w, h]| (x as usize, y as usize, w as usize, h as usize))
        .unwrap_or((0, 0, raw.width, raw.height))
}

/// White-balance multipliers [r, g, b] to apply in linear camera space.
///
/// Custom WB is **anchored at the as-shot estimate**: we invert the CCT model
/// to find what temp/tint the camera's as-shot multipliers read as, then apply
/// the user's setting as a *relative* move from there — so dialing in exactly
/// the as-shot temp/tint reproduces the as-shot render (the Lightroom
/// semantic, and the fix for the "As-shot renders cooler than reported"
/// mismatch, #38). The calibration's gains map Lightroom's slider units onto
/// the model's.
fn effective_wb(
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    calib: &Calibration,
    short: Option<&crate::dcp::NormalizedWhite>,
    xy: Option<&crate::dcp::NormalizedWhite>,
) -> [f32; 3] {
    let normalized = short.or(xy);
    let c = raw.metadata.wb_coeffs;
    let as_shot = normalized.map_or([c[0], c[1], c[2]], |white| white.gains);
    match settings.white_balance {
        WhiteBalance::AsShot => as_shot,
        WhiteBalance::Custom { temperature, tint } => {
            let m = &raw.metadata.color_matrix;
            let (t0, tint0) =
                normalized.map_or_else(|| raw.as_shot_temp_tint(), |white| white.estimate);
            // What this white balance is *labeled* on the user's scale: our
            // model estimate corrected by the fitted estimator-vs-Lightroom
            // label bias. The user's setting is an offset from that label —
            // in mired (temp) and tint units — scaled by the fitted unit
            // gains and applied to the model's own anchor.
            let mut anchor_mired = 1e6 / t0;
            let mut label_mired = anchor_mired + calib.wb_temp_bias_mired;
            if xy.is_some() {
                // Start at the actual limits of both scales. The displayed
                // label stops at 50,000 K and cct_to_xyz at 25,000 K.
                label_mired = label_mired.max(20.);
                anchor_mired = anchor_mired.max(40.);
            }
            let label_tint = tint0 + calib.wb_tint_bias;
            let mired = anchor_mired + calib.wb_temp_gain * (1e6 / temperature - label_mired);
            let tint = tint0 + calib.wb_tint_gain * (tint - label_tint);
            let anchor = color::wb_multipliers_for(m, t0, tint0);
            let moved = color::wb_multipliers_for(m, 1e6 / mired.max(20.0), tint);
            [
                as_shot[0] * moved[0] / anchor[0].max(1e-4),
                as_shot[1],
                as_shot[2] * moved[2] / anchor[2].max(1e-4),
            ]
        }
    }
}

/// Per-render sensor context. Hoists the values that are constant across a
/// render — the CFA cell table (one entry per mosaic cell), per-cell black
/// levels, and normalization reciprocals — out of the per-pixel hot loop, so
/// the inner demosaic does only table lookups, a subtract, and a multiply (no
/// string parsing or divides). The tables size to the CFA repeat, so 2×2 Bayer
/// (4 cells) and 6×6 X-Trans (36 cells) share one code path.
struct Frame<'a> {
    samples: &'a [u16],
    width: usize,
    height: usize,
    /// CFA repeat dimensions (width, height): 2×2 for Bayer, 6×6 for X-Trans.
    cfa_w: usize,
    cfa_h: usize,
    /// Plane index (0=R, 1=G, 2=B) by mosaic cell `(y%cfa_h)*cfa_w + (x%cfa_w)`.
    cfa_plane: Vec<usize>,
    /// Black level by mosaic cell.
    black: Vec<f32>,
    /// `1 / (white - black)` by mosaic cell.
    inv_range: Vec<f32>,
    /// True Bayer 2×2 (one R, one B, two G on a diagonal) — the precondition
    /// for the MHC kernels, classified once here instead of per pixel. A
    /// non-Bayer 2×2 pattern keeps the plain bilinear path.
    bayer: bool,
}

impl<'a> Frame<'a> {
    fn new(raw: &'a DecodedRaw) -> Self {
        let white = raw.metadata.white_level.max(1) as f32;
        let bl = &raw.metadata.black_levels;
        let (cfa_w, cfa_h) = raw.metadata.cfa_dims();
        let cells = cfa_w * cfa_h;
        // Black level per mosaic cell: per-cell when the decoder provides one
        // for each (e.g. Bayer's 4), else a single shared level (or none).
        let black: Vec<f32> = (0..cells)
            .map(|i| match bl.len() {
                0 => 0.0,
                n if n >= cells => bl[i],
                _ => bl[0],
            })
            .collect();
        let inv_range: Vec<f32> = black.iter().map(|&b| 1.0 / (white - b).max(1.0)).collect();
        let cfa_plane: Vec<usize> = (0..cells)
            .map(|i| raw.metadata.cfa_color_at(i / cfa_w, i % cfa_w).plane())
            .collect();
        // True Bayer: both Gs on one diagonal of the 2×2, R and B on the other.
        let bayer = cfa_w == 2 && cfa_h == 2 && {
            let g_diag = |a: usize, b: usize| cfa_plane[a] == 1 && cfa_plane[b] == 1;
            let rb_diag =
                |a: usize, b: usize| cfa_plane[a] != 1 && cfa_plane[a] + cfa_plane[b] == 2;
            (g_diag(0, 3) && rb_diag(1, 2)) || (g_diag(1, 2) && rb_diag(0, 3))
        };
        Frame {
            samples: &raw.samples,
            width: raw.width,
            height: raw.height,
            cfa_w,
            cfa_h,
            cfa_plane,
            black,
            inv_range,
            bayer,
        }
    }

    /// Length of the CFA repeat in its longer axis. A window of this size is
    /// guaranteed to span a full period in both axes, so it contains every
    /// mosaic color — used to size demosaic windows for non-Bayer sensors.
    #[inline]
    fn cfa_period(&self) -> usize {
        self.cfa_w.max(self.cfa_h).max(1)
    }

    #[inline]
    fn phase(&self, x: usize, y: usize) -> usize {
        (y % self.cfa_h) * self.cfa_w + (x % self.cfa_w)
    }

    #[inline]
    fn plane_at(&self, x: usize, y: usize) -> usize {
        self.cfa_plane[self.phase(x, y)]
    }

    /// Black/white-normalized sample at absolute mosaic pixel (x, y), in [0, ~1].
    #[inline]
    fn norm_at(&self, x: usize, y: usize) -> f32 {
        let p = self.phase(x, y);
        let s = self.samples[y * self.width + x] as f32;
        (s - self.black[p]).max(0.0) * self.inv_range[p]
    }

    /// Keep the negative half of sensor noise when estimating local statistics.
    #[inline]
    fn signed_at(&self, x: usize, y: usize) -> f32 {
        let p = self.phase(x, y);
        (self.samples[y * self.width + x] as f32 - self.black[p]) * self.inv_range[p]
    }

    /// Full-resolution color reconstruction at absolute pixel (x, y). For a
    /// 2×2 Bayer mosaic this is gradient-corrected linear interpolation
    /// (Malvar–He–Cutler), falling back to plain bilinear in the ≤2px mosaic
    /// edge band where the 5×5 window doesn't fit. For larger CFA repeats
    /// (e.g. 6×6 X-Trans) a small window can miss a color, so it averages a
    /// pattern-sized centered block, which is guaranteed to contain all
    /// three. Softer than a true X-Trans-aware interpolation, but correct and
    /// artifact-free.
    #[inline]
    fn demosaic_full_res(&self, x: usize, y: usize) -> [f32; 3] {
        if self.cfa_w == 2 && self.cfa_h == 2 {
            return if self.bayer && x >= 2 && y >= 2 && x + 2 < self.width && y + 2 < self.height {
                self.demosaic_mhc(x, y)
            } else {
                self.demosaic_bilinear(x, y)
            };
        }
        let n = self.cfa_period();
        let x0 = x.saturating_sub(n / 2);
        let y0 = y.saturating_sub(n / 2);
        self.demosaic_block(x0, y0, n)
    }

    /// Gradient-corrected linear Bayer demosaic (Malvar–He–Cutler 2004) at
    /// absolute pixel (x, y): bilinear estimates plus a Laplacian correction
    /// from the pixel's own channel, which is what suppresses the zipper /
    /// false-color artifacts plain bilinear leaves on fine detail (#89). The
    /// fixed 5×5 kernels are applied **by geometry** (which mosaic positions
    /// carry which color is read off `plane_at`), so any of the four 2×2
    /// Bayer orders works — RGGB is not assumed. Caller guarantees the 5×5
    /// window fits inside the mosaic.
    fn demosaic_mhc(&self, x: usize, y: usize) -> [f32; 3] {
        let at = |x, y| self.norm_at(x, y);
        let c = at(x, y);
        // Distance-1/-2 axials and distance-1 diagonals of the 5×5 window
        // (in-bounds by the caller's guarantee, so plain usize arithmetic).
        let (n, s, w, e) = (at(x, y - 1), at(x, y + 1), at(x - 1, y), at(x + 1, y));
        let (n2, s2) = (at(x, y - 2), at(x, y + 2));
        let (w2, e2) = (at(x - 2, y), at(x + 2, y));
        let diag = at(x - 1, y - 1) + at(x + 1, y - 1) + at(x - 1, y + 1) + at(x + 1, y + 1);
        let axial2 = n2 + s2 + w2 + e2;

        let own = self.plane_at(x, y);
        let mut out = [0.0f32; 3];
        out[own] = c;
        if own == 1 {
            // G site: the missing colors sit on the axial neighbors — in-row
            // and in-column carry different ones, and which is R vs B depends
            // on the Bayer order (`Frame::bayer` vouches this is one), so ask
            // the mosaic. One kernel shape serves both axes, fed its own
            // near/far sums and the crosswise distance-2 pair.
            let est = |near: f32, far: f32, cross2: f32| {
                (5.0 * c + 4.0 * near - diag - far + 0.5 * cross2) / 8.0
            };
            let row = self.plane_at(x + 1, y);
            out[row] = est(w + e, w2 + e2, n2 + s2);
            out[2 - row] = est(n + s, n2 + s2, w2 + e2);
        } else {
            // R or B site: G comes from the axial cross, the opposite color
            // from the diagonals; both corrected by the own-channel Laplacian.
            out[1] = (4.0 * c + 2.0 * (n + s + w + e) - axial2) / 8.0;
            out[2 - own] = (6.0 * c + 2.0 * diag - 1.5 * axial2) / 8.0;
        }
        // The corrections can undershoot near hard edges; light can't.
        out.map(|ch| ch.max(0.0))
    }

    /// Bilinear Bayer demosaic at absolute pixel (x, y): the pixel's own CFA
    /// color is taken directly; the other two are averaged from same-color
    /// neighbors in the 3×3 window (edges clamp). Returns linear camera RGB.
    #[inline]
    fn demosaic_bilinear(&self, x: usize, y: usize) -> [f32; 3] {
        let w = self.width as i64;
        let h = self.height as i64;
        let mut sum = [0.0f32; 3];
        let mut cnt = [0u32; 3];
        let mut center = 0.0f32;
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                let xx = (x as i64 + dx).clamp(0, w - 1) as usize;
                let yy = (y as i64 + dy).clamp(0, h - 1) as usize;
                let v = self.norm_at(xx, yy);
                if dx == 0 && dy == 0 {
                    center = v;
                }
                sum[self.plane_at(xx, yy)] += v;
                cnt[self.plane_at(xx, yy)] += 1;
            }
        }
        let own = self.plane_at(x, y);
        let mut out = [0.0f32; 3];
        for (ch, o) in out.iter_mut().enumerate() {
            *o = if ch == own {
                center
            } else if cnt[ch] > 0 {
                sum[ch] / cnt[ch] as f32
            } else {
                0.0
            };
        }
        out
    }

    /// Block-averaging demosaic: average every photosite by CFA color over an
    /// `n × n` block (n ≥ 2 always covers all three colors for a Bayer sensor).
    /// Cheap, parallel-friendly, and artifact-free — ideal for previews.
    #[inline]
    fn demosaic_block(&self, x0: usize, y0: usize, n: usize) -> [f32; 3] {
        self.block_mean::<false>(x0, y0, n, n)
    }

    #[inline]
    fn block_mean<const SIGNED: bool>(&self, x0: usize, y0: usize, w: usize, h: usize) -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut cnt = [0u32; 3];
        for dy in 0..h {
            let y = y0 + dy;
            if y >= self.height {
                break;
            }
            for dx in 0..w {
                let x = x0 + dx;
                if x >= self.width {
                    break;
                }
                sum[self.plane_at(x, y)] += if SIGNED {
                    self.signed_at(x, y)
                } else {
                    self.norm_at(x, y)
                };
                cnt[self.plane_at(x, y)] += 1;
            }
        }
        [
            sum[0] / cnt[0].max(1) as f32,
            sum[1] / cnt[1].max(1) as f32,
            sum[2] / cnt[2].max(1) as f32,
        ]
    }
}

/// Resolution of the precomputed tone curve (display domain [0,1]). 1024 steps
/// is 4× finer than 8-bit output, so the lookup adds no visible banding.
const TONE_LUT_SIZE: usize = 1024;

/// Smooth 0→1 ramp between `a` and `b` (the classic `3t²−2t³` Hermite step).
#[inline]
pub(crate) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Blend a display value toward the smoothstep S-curve around 0.5
/// (+strength), or toward its analytic inverse (−strength). Above a full
/// blend (|strength| > 1, capped at 2) the curve composes onto itself so the
/// response keeps growing. Shared by the contrast slider and dehaze.
fn contrast_blend(v: f32, strength: f32) -> f32 {
    let strength = strength.clamp(-2.0, 2.0);
    let curve = |v: f32| -> f32 {
        if strength >= 0.0 {
            smoothstep(0.0, 1.0, v)
        } else {
            0.5 - ((1.0 - 2.0 * v).clamp(-1.0, 1.0).asin() / 3.0).sin()
        }
    };
    let s = strength.abs();
    let v = if s <= 1.0 {
        v + (curve(v) - v) * s
    } else {
        let once = curve(v);
        once + (curve(once) - once) * (s - 1.0)
    };
    v.clamp(0.0, 1.0)
}

/// Parametric tone curve assembled from the basic sliders, all normalized to
/// [-1,1], with per-slider response scales/windows taken from the
/// [`Calibration`] (fit per family against the Lightroom sweeps). Applied to
/// each (gamma-encoded) channel; inactive when every slider is zero, so it
/// composes cleanly atop the base profile curve.
struct ToneCurve {
    contrast: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    calib: Calibration,
}

impl ToneCurve {
    fn from_settings(s: &DevelopSettings, calib: &Calibration) -> Option<ToneCurve> {
        let (highlights, shadows) = if s.uses_adaptive_tone() {
            (0., 0.)
        } else {
            (s.highlights, s.shadows)
        };
        ToneCurve::from_sliders([s.contrast, highlights, shadows, s.whites, s.blacks], calib)
    }

    /// The curve for raw slider values `[contrast, highlights, shadows,
    /// whites, blacks]` (each -100..=100) — the one constructor shared by the
    /// global sliders and per-mask local adjustments, so local tone can never
    /// fork from the calibrated global math. `None` when every slider is 0.
    fn from_sliders(v: [f32; 5], calib: &Calibration) -> Option<ToneCurve> {
        v.iter().any(|&v| v != 0.0).then(|| ToneCurve {
            contrast: v[0] / 100.0,
            highlights: v[1] / 100.0,
            shadows: v[2] / 100.0,
            whites: v[3] / 100.0,
            blacks: v[4] / 100.0,
            calib: calib.clone(),
        })
    }

    /// Map one display-referred value through the curve: levels (blacks/whites)
    /// → region lift (highlights/shadows) → contrast S-curve.
    fn apply(&self, v: f32) -> f32 {
        let c = &self.calib;
        // Fitted response shaping: sign(x)·|x|^gamma per tonal slider.
        let shaped = |x: f32, gamma: f32| x.signum() * x.abs().powf(gamma);
        let hi = shaped(self.highlights, c.tone_gamma[0]);
        let sh = shaped(self.shadows, c.tone_gamma[1]);
        let wh = shaped(self.whites, c.tone_gamma[2]);
        let bl = shaped(self.blacks, c.tone_gamma[3]);
        // 1. Levels: blacks lift/crush the floor, whites pull the ceiling.
        let bp = -bl * Calibration::signed(c.blacks_range, bl);
        let wp = 1.0 - wh * Calibration::signed(c.whites_range, wh);
        let mut v = ((v - bp) / (wp - bp).max(1e-3)).clamp(0.0, 1.0);
        // 2. Region-weighted lift; +brightens, −recovers. Weights are localized
        // to each end so midtones stay put.
        v += hi
            * Calibration::signed(c.highlights_strength, hi)
            * smoothstep(c.highlights_window[0], c.highlights_window[1], v);
        v += sh
            * Calibration::signed(c.shadows_strength, sh)
            * (1.0 - smoothstep(c.shadows_window[0], c.shadows_window[1], v));
        let v = v.clamp(0.0, 1.0);
        // 3. Contrast: the shared S-curve blend, scaled by the fitted
        // per-sign response.
        contrast_blend(
            v,
            self.contrast * Calibration::signed(c.contrast_scale, self.contrast),
        )
    }
}

/// Chroma adjustments: the user's saturation/vibrance sliders (normalized to
/// [-1,1]) composed with the base profile's chroma gain and chroma-by-luma
/// curve. Inactive when the sliders are zero and the profile terms neutral.
#[derive(Clone, PartialEq)]
struct ColorAdjust {
    /// Saturation slider's chroma factor (`1 + sign·scale·|v|^gamma`, fitted
    /// per-sign response) — constant per render, so computed once here.
    saturation_factor: f32,
    /// Vibrance factor *before* the per-pixel saturation weight:
    /// `sign·scale·|v|`. Zero when the slider is at rest.
    vibrance_coeff: f32,
    /// Exponent on the per-pixel `(1 − current saturation)` vibrance weight.
    vibrance_weight: f32,
    /// Distance from full saturation and weight at the power curve join.
    vibrance_knee: Option<(f32, f32)>,
    /// Base-profile chroma gain (from [`Calibration::base_chroma`]).
    chroma_gain: f32,
    /// Base-profile chroma-by-luma gains ([`Calibration::chroma_by_luma`]).
    chroma_by_luma: [f32; 4],
    /// V2 linear-light Saturation/Vibrance pass when `linear_color_adjust` is active.
    linear: Option<color_adjust::LinearColor>,
}

impl ColorAdjust {
    fn from_settings(
        s: &DevelopSettings,
        chroma_gain: f32,
        chroma_by_luma: [f32; 4],
        calib: &Calibration,
    ) -> Option<ColorAdjust> {
        ColorAdjust::from_sliders(
            s.saturation,
            s.vibrance,
            chroma_gain,
            chroma_by_luma,
            s.process_version,
            s.smooth_vibrance && crate::develop::supports_smooth_vibrance(s),
            s.process_version == ProcessVersion::V2 && s.linear_color_adjust,
            calib,
        )
    }

    /// The adjustment for raw `saturation`/`vibrance` slider values (each
    /// -100..=100) — shared by the global sliders (which compose the profile's
    /// chroma terms) and per-mask local adjustments (which pass the neutral
    /// `1.0` / `[1.0; 4]`), so local color can never fork from the calibrated
    /// global math. `None` when everything is neutral.
    #[allow(clippy::too_many_arguments)]
    fn from_sliders(
        saturation: f32,
        vibrance: f32,
        chroma_gain: f32,
        chroma_by_luma: [f32; 4],
        version: ProcessVersion,
        smooth: bool,
        linear_adjust: bool,
        calib: &Calibration,
    ) -> Option<ColorAdjust> {
        (saturation != 0.0 || vibrance != 0.0 || chroma_gain != 1.0 || chroma_by_luma != [1.0; 4])
            .then(|| {
                let sat = saturation / 100.0;
                let gentle = smooth && vibrance > 0.;
                // Start gently, then restore the full slider range above
                // +50 without a change of slope at the midpoint. Widen the
                // transition in step with gain to limit the slope near black.
                let upper = ((vibrance - 50.) / 50.).clamp(0., 1.);
                let bend = upper * upper;
                let scale = 1. + 0.5 * bend;
                let strength = if gentle {
                    vibrance * ((2. / 3.) * scale)
                } else {
                    vibrance
                };
                let vib = strength / 100.0;
                let exponent = calib.vibrance_sat_weight.max(0.0);
                let saturation_factor = 1.0
                    + sat.signum()
                        * Calibration::signed(calib.saturation_scale, sat)
                        * sat
                            .abs()
                            .powf(Calibration::signed(calib.saturation_gamma, sat));
                let linear = linear_adjust
                    .then(|| color_adjust::LinearColor::new(saturation, vibrance, smooth))
                    .flatten();
                // Both fitted factors can go negative near their lower stops.
                // In V2 a fully desaturated pixel must stay gray even where
                // negative Vibrance would make the product positive again.
                ColorAdjust {
                    saturation_factor: match version {
                        ProcessVersion::V1 => saturation_factor,
                        ProcessVersion::V2 => saturation_factor.max(0.),
                    },
                    vibrance_coeff: vib.signum()
                        * Calibration::signed(calib.vibrance_scale, vib)
                        * vib.abs(),
                    vibrance_weight: exponent,
                    vibrance_knee: gentle.then(|| {
                        let knee: f32 = 0.16 * (1. + bend);
                        (knee, knee.powf(exponent))
                    }),
                    chroma_gain,
                    chroma_by_luma,
                    linear,
                }
            })
    }

    // The original power curve has infinite slope as one channel reaches
    // black for exponents below one. Match its value and first derivative
    // at the join while bringing the weight smoothly to zero at full saturation.
    #[inline]
    fn vibrance_response(&self, rest: f32) -> f32 {
        if let Some((knee, join)) = self.vibrance_knee {
            if rest < knee {
                let t = rest / knee;
                let t2 = t * t;
                return join * t * (1. + (1. - self.vibrance_weight) * 0.25 * (1. - t2 * t2));
            }
        }
        rest.powf(self.vibrance_weight)
    }

    /// Scale chroma around luma. Vibrance is weighted by `(1 − current_sat)^w`
    /// so it spares already-saturated pixels (fitted exponent `w`); saturation
    /// is uniform; both slider responses are `1 + sign·scale·|v|^gamma` with
    /// fitted per-sign scales (precomputed in `from_settings` — this runs per
    /// pixel). The profile's chroma-by-luma curve is sampled piecewise-
    /// linearly at the pixel's luma.
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        let t = (luma.clamp(0.0, 1.0) * 3.0).min(2.999);
        let (i, f) = (t as usize, t - t.floor());
        let by_luma =
            self.chroma_by_luma[i] + (self.chroma_by_luma[i + 1] - self.chroma_by_luma[i]) * f;
        if let Some(linear) = &self.linear {
            let base_f = (self.chroma_gain * by_luma).max(0.0);
            let base = if base_f != 1.0 {
                std::array::from_fn(|i| (luma + (rgb[i] - luma) * base_f).clamp(0.0, 1.0))
            } else {
                rgb
            };
            return linear.apply(base);
        }
        let vib_f = if self.vibrance_coeff != 0.0 {
            let mx = rgb[0].max(rgb[1]).max(rgb[2]);
            let mn = rgb[0].min(rgb[1]).min(rgb[2]);
            let cur_sat = if mx > 1e-4 { (mx - mn) / mx } else { 0.0 };
            1.0 + self.vibrance_coeff * self.vibrance_response(1.0 - cur_sat)
        } else {
            1.0
        };
        let f = (self.chroma_gain * by_luma * vib_f * self.saturation_factor).max(0.0);
        std::array::from_fn(|i| (luma + (rgb[i] - luma) * f).clamp(0.0, 1.0))
    }
}

fn resolve_mask_coverage(
    mask: &Mask,
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    pre_local: Option<&[[f32; 3]]>,
) -> Vec<f32> {
    let orientation = raw.metadata.orientation.then(
        settings
            .orientation
            .unwrap_or(crate::metadata::Orientation::Normal),
    );
    let frame = CoverageFrame {
        full_w: working.full_dims.0,
        full_h: working.full_dims.1,
        origin: working.origin,
        buf_w: working.width,
        buf_h: working.height,
        orientation,
        crop: settings.crop.unwrap_or_default(),
        space: FrameSpace::Working,
    };
    match pre_local {
        Some(disp) if mask.coverage_needs_pixels() => {
            rasterize_with_range(mask, &frame, Some(disp), |i, component| {
                component.range.map_or(1.0, |range| range.weight(disp[i]))
            })
        }
        _ => rasterize_coverage(mask, &frame),
    }
}

/// Per-slider strength of the local Temp/Tint shift at ±100, as a fractional
/// channel gain before luma normalization.
///
/// Unlike everything in [`Calibration`], these are **not** fit against
/// Lightroom reference renders — the calibration harness fits *global* slider
/// sweeps (see `crate::test_support`'s sweep table, which has no per-mask
/// entries), so there is no fixture to fit a per-mask slider against. They're
/// chosen so ±100 is a visibly strong but non-destructive shift, in the same
/// range as Lightroom's local Temp/Tint extremes. Keeping them here rather
/// than in `Calibration` keeps that struct's contract honest: everything in it
/// was measured.
const LOCAL_TEMP_GAIN: f32 = 0.30;
const LOCAL_TINT_GAIN: f32 = 0.20;
/// By-eye display-space chroma push at saturation 100 and full band weight.
const GRADE_TINT_GAIN: f32 = 0.20;
/// By-eye lightness shift at luminance ±100 and full band weight.
const GRADE_LUMA_GAIN: f32 = 0.25;

/// Slider → linear-light RGB gains for a mask's Temp/Tint.
///
/// Deliberately *not* the global white balance ([`effective_wb`]): that is a
/// **camera-space** gain applied before `cam2rgb`, and it doesn't commute with
/// the matrix, so a [`LocalPass`] after camera conversion cannot replay it.
/// This is Lightroom's own model for local
/// temp/tint: a relative working-space channel gain, documented as a
/// divergence from the global Kelvin slider rather than an estimate of it.
///
/// The gains are normalized to preserve a neutral pixel's luma, so these
/// sliders shift color and never brightness — that stays Exposure's job.
fn local_wb_gains(temp: f32, tint: f32) -> [f32; 3] {
    let t = (temp / 100.0).clamp(-3.0, 3.0);
    let u = (tint / 100.0).clamp(-3.0, 3.0);
    // +temp warms (red up, blue down); +tint goes magenta (green down, red and
    // blue up by half as much each, so the pair stays roughly luma-balanced
    // before normalization).
    let mut gains = [
        (1.0 + LOCAL_TEMP_GAIN * t) * (1.0 + 0.5 * LOCAL_TINT_GAIN * u),
        1.0 - LOCAL_TINT_GAIN * u,
        (1.0 - LOCAL_TEMP_GAIN * t) * (1.0 + 0.5 * LOCAL_TINT_GAIN * u),
    ];
    let luma = 0.2126 * gains[0] + 0.7152 * gains[1] + 0.0722 * gains[2];
    for gain in &mut gains {
        *gain = (*gain / luma.max(1e-4)).max(0.0);
    }
    gains
}

#[inline]
fn display_luma(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

#[derive(Clone, Copy, PartialEq)]
struct PreparedGradeWheel {
    tint: [f32; 3],
    luma: f32,
}

impl PreparedGradeWheel {
    fn new(wheel: GradeWheel) -> Self {
        let mut tint = color::hsv_to_rgb(wheel.hue, 1.0, 1.0);
        let tint_luma = display_luma(tint);
        let strength = wheel.sat.clamp(0.0, 100.0) / 100.0 * GRADE_TINT_GAIN;
        for channel in &mut tint {
            *channel = (*channel - tint_luma) * strength;
        }
        PreparedGradeWheel {
            tint,
            luma: wheel.luma.clamp(-100.0, 100.0) / 100.0 * GRADE_LUMA_GAIN,
        }
    }
}

/// Display-referred Color Grading compiled into per-wheel tint vectors,
/// luminance shifts, and tonal crossover edges.
#[derive(Clone, PartialEq)]
struct GradePass {
    shadows: PreparedGradeWheel,
    midtones: PreparedGradeWheel,
    highlights: PreparedGradeWheel,
    global: PreparedGradeWheel,
    edges: [f32; 4],
}

impl GradePass {
    fn from_grade(grade: &ColorGrade) -> Option<Self> {
        if grade.is_identity() {
            return None;
        }
        let balance = grade.balance.clamp(-100.0, 100.0) / 100.0;
        let blending = grade.blending.clamp(0.0, 100.0) / 100.0;
        let low_center = 0.25 - 0.25 * balance;
        let high_center = 0.75 - 0.25 * balance;
        let half_width = 0.05 + 0.30 * blending;
        Some(GradePass {
            shadows: PreparedGradeWheel::new(grade.shadows),
            midtones: PreparedGradeWheel::new(grade.midtones),
            highlights: PreparedGradeWheel::new(grade.highlights),
            global: PreparedGradeWheel::new(grade.global),
            edges: [
                low_center - half_width,
                low_center + half_width,
                high_center - half_width,
                high_center + half_width,
            ],
        })
    }

    #[inline]
    fn apply(&self, display: [f32; 3]) -> [f32; 3] {
        let y = display_luma(display);
        let shadow_weight = 1.0 - smoothstep(self.edges[0], self.edges[1], y);
        let highlight_weight = smoothstep(self.edges[2], self.edges[3], y);
        let midtone_weight = (1.0 - shadow_weight - highlight_weight).max(0.0);
        let guard = (4.0 * y * (1.0 - y)).clamp(0.0, 1.0);

        let mut out = std::array::from_fn(|channel| {
            display[channel]
                + (self.shadows.tint[channel] * shadow_weight
                    + self.midtones.tint[channel] * midtone_weight
                    + self.highlights.tint[channel] * highlight_weight
                    + self.global.tint[channel])
                    * guard
        });
        let delta_luma = (self.shadows.luma * shadow_weight
            + self.midtones.luma * midtone_weight
            + self.highlights.luma * highlight_weight
            + self.global.luma)
            * guard;
        if delta_luma != 0.0 {
            let scale = (y + delta_luma).max(0.0) / y.max(1e-4);
            out = out.map(|channel| channel * scale);
        }
        out.map(|channel| channel.clamp(0.0, 1.0))
    }
}

/// One local-adjustment mask resolved against a specific render: rasterized
/// coverage plus the mask's adjustments compiled into apply-ready form.
/// Earlier sRGB revisions put Exposure in the local display LUT. New
/// Adaptive tone sums EV before the profile can clip bright channels.
/// Saturation/vibrance reuse [`ColorAdjust`] with neutral profile terms.
struct LocalPass<'a> {
    spatial_dehaze: f32,
    /// V2 wide Linear defers exposure until global and local light gains
    /// can be applied together, ahead of tone curves and the SDR boundary.
    linear_exposure: f32,
    scene: Option<scene_mapping::Mapping<'a>>,
    /// Highlights, Shadows and scene Exposure (EV) inside the mask.
    tone_amounts: [f32; 3],
    /// `[0,1]` coverage per working pixel (see [`crate::mask`]).
    coverage: Vec<f32>,
    opacity: f32,
    /// Temp/Tint as linear-light RGB gains ([`local_wb_gains`]); `None` when
    /// both sliders are at rest.
    wb: Option<[f32; 3]>,
    /// Exposure + dehaze + tone as one display-domain LUT; `None` when all
    /// three are at rest.
    lut: Option<Box<[f32; TONE_LUT_SIZE]>>,
    /// Hue rotation in degrees; `None` when the slider is at rest.
    hue: Option<f32>,
    color: Option<ColorAdjust>,
    grade: Option<GradePass>,
    /// Local Sharpness: a whole-image spatial pass, so unlike the other
    /// fields it isn't run per-pixel by [`Self::apply`] — the caller applies
    /// it as a post-pass over the full buffer, blended by [`Self::coverage`].
    sharpen: Option<SharpenPass>,
    /// Local Noise uses one filter amount (the same setting for
    /// both color and luminance — there's no per-mask two-slider split).
    /// `None` when the slider is at rest, a crop receives no contribution,
    /// or manual denoising is bypassed. Applied per-pixel like the LUT/color
    /// fields, but needs the camera pixel and (x, y), not just `disp`, so it
    /// is blended in by the caller before calling [`Self::apply`].
    noise: Option<std::sync::Arc<ManualNr<'a>>>,
    /// Only Noise can fade independently of other adjustments on the mask.
    noise_opacity: f32,
}

impl<'a> LocalPass<'a> {
    /// Resolve one mask for this render, or `None` when it cannot change any
    /// pixel (identity adjustments or zero opacity) — identity masks cost
    /// nothing, so `masks: []` and unpainted masks leave renders untouched.
    /// Returns `None` on cancellation too (propagated from preparing the
    /// mask's own Local Noise pass, the only part of `build` that can be
    /// cancelled).
    fn build(
        m: &Mask,
        source: &mut blend_cache::Source<'a>,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        pipeline: &DisplayPipeline<'_>,
        pre_local: Option<&[[f32; 3]]>,
        cancel: Option<&AtomicBool>,
    ) -> Option<LocalPass<'a>> {
        let working = source.head;
        let a = &m.adjustments;
        if a.is_identity() || m.opacity <= 0.0 {
            return None;
        }
        let calib = pipeline.calib;
        let combine = scene_mapping::combine_masks(settings);
        let scene = if combine {
            None
        } else {
            scene_mapping::Mapping::prepare(
                working,
                raw,
                settings,
                pipeline.short_gains,
                Some((a.highlights, a.shadows)),
                cancel,
            )?
        };
        let (hi, sh) = if combine || scene.is_some() {
            (0., 0.)
        } else {
            (a.highlights, a.shadows)
        };
        let tone = ToneCurve::from_sliders([a.contrast, hi, sh, a.whites, a.blacks], calib);
        // Dehaze is the global slider's own math (see `DisplayPipeline::new`),
        // not a local variant: it is a value-domain veil term plus a chroma
        // gain, so it folds into this LUT and into `ColorAdjust`'s already
        // parameterized `chroma_gain` exactly. Ordering matters for that
        // equivalence. Keep the earlier display-LUT order for saved
        // edits. Wide Linear has its own gain and feather handling.
        let (dehaze, spatial_dehaze) = if settings.uses_spatial_dehaze() {
            (0., a.dehaze)
        } else {
            (a.dehaze / 100., 0.)
        };
        let dehaze_amount =
            (dehaze * Calibration::signed(calib.dehaze_strength, dehaze)).clamp(-0.9, 0.9);
        let (exposure, linear_exposure, scene_ev) = if settings.uses_wide_linear() {
            (0., 2.0f32.powf(a.exposure), 0.)
        } else if combine && settings.adaptive_tone_version.scene_exposure() {
            (0., 1., a.exposure)
        } else {
            (a.exposure, 1., 0.)
        };
        let lut = (exposure != 0.0 || tone.is_some() || dehaze_amount != 0.0).then(|| {
            let gain = 2.0f32.powf(exposure);
            Box::new(std::array::from_fn(|i| {
                let v = i as f32 / (TONE_LUT_SIZE - 1) as f32;
                let mut v = if exposure != 0.0 {
                    color::srgb_gamma(color::srgb_linearize(v) * gain).clamp(0.0, 1.0)
                } else {
                    v
                };
                if dehaze_amount != 0.0 {
                    v = if dehaze_amount > 0.0 {
                        ((v - dehaze_amount) / (1.0 - dehaze_amount)).clamp(0.0, 1.0)
                    } else {
                        v * (1.0 + dehaze_amount) - dehaze_amount
                    };
                    v = contrast_blend(v, calib.dehaze_contrast * dehaze);
                }
                if let Some(tone) = &tone {
                    v = tone.apply(v);
                }
                v
            }))
        });
        let color = ColorAdjust::from_sliders(
            a.saturation,
            a.vibrance,
            1.0 + calib.dehaze_chroma * dehaze,
            [1.0; 4],
            settings.process_version,
            a.smooth_vibrance && crate::develop::supports_smooth_vibrance(settings),
            settings.process_version == ProcessVersion::V2 && settings.linear_color_adjust,
            calib,
        );
        let sharpen = if settings.uses_float_sharpen() {
            float_sharpen::local(a.sharpness, calib, working)
        } else {
            SharpenPass::for_local(a.sharpness, calib, working)
        };
        let (amount, noise_opacity, blend) = manual::local_noise(settings, m);
        let opacity = m.opacity.clamp(0.0, 1.0);
        let resolve = || resolve_mask_coverage(m, working, raw, settings, pre_local);
        // Only resolve early on cropped heads. On whole frames keep the coverage
        // allocation out of the peak memory used by temporary Noise buffers.
        let cropped = (working.width, working.height) != working.full_dims;
        let early = if cropped && amount > 0.0 {
            if is_cancelled(cancel) {
                return None;
            }
            Some(resolve())
        } else {
            None
        };
        // Match both Noise blend paths across the entire padded head. Even
        // a faint feather outside the viewport can affect its edge.
        let noise = if amount > 0.0
            && early
                .as_ref()
                .is_none_or(|coverage| coverage.iter().any(|&c| c * noise_opacity > 0.0))
        {
            source.prepare(raw, settings, calib, amount, blend, cancel)?
        } else {
            None
        };
        Some(LocalPass {
            spatial_dehaze,
            linear_exposure,
            scene,
            tone_amounts: [a.highlights, a.shadows, scene_ev],
            coverage: early.unwrap_or_else(resolve),
            opacity,
            wb: (a.temp != 0.0 || a.tint != 0.0).then(|| local_wb_gains(a.temp, a.tint)),
            lut,
            sharpen,
            noise,
            noise_opacity,
            hue: (a.hue != 0.0).then(|| a.hue / 100.0 * 180.0),
            color,
            grade: GradePass::from_grade(&a.color_grade),
        })
    }

    /// The pixel's locally adjusted value, blended in by coverage `c` (0..=1).
    #[inline]
    fn apply(&self, disp: [f32; 3], c: f32) -> [f32; 3] {
        let mut local = disp;
        // Stage order mirrors the global pipeline (`DisplayPipeline::apply`:
        // white balance → exposure → tone → color) as closely as a
        // display-referred pass can. Hue sits between tone and saturation so
        // Vibrance/Saturation act on the rotated color, which is what dragging
        // Hue and then Saturation looks like it should do.
        if let Some(gains) = &self.wb {
            // Channel gains are multiplicative on linear radiance, so this has
            // to happen in linear light, not on the gamma-encoded values.
            local = std::array::from_fn(|i| {
                color::srgb_gamma(color::srgb_linearize(local[i]) * gains[i])
            });
        }
        if let Some(lut) = &self.lut {
            for ch in &mut local {
                *ch = lut[(*ch * (TONE_LUT_SIZE - 1) as f32 + 0.5) as usize];
            }
        }
        if let Some(degrees) = self.hue {
            local = color::rotate_hue(local, degrees);
        }
        if let Some(adj) = &self.color {
            local = adj.apply(local);
        }
        if let Some(grade) = &self.grade {
            local = grade.apply(local);
        }
        if c >= 1.0 {
            // Exact at full coverage, so a full-coverage mask reproduces the
            // global sliders bit-for-bit (the equivalence tests rely on it).
            local
        } else {
            std::array::from_fn(|i| disp[i] + (local[i] - disp[i]) * c)
        }
    }
}

/// Below this Gaussian sigma (in render pixels) the blur kernel is a
/// near-identity and the unsharp mask would vanish, so the photo render skips
/// the pass outright — matching Lightroom, where sharpening is only visible
/// near 1:1. The mask *overlay* instead clamps up to it (Lightroom shows the
/// masking overlay at any zoom).
const MIN_SHARPEN_SIGMA: f32 = 0.35;

/// Fixed radius/detail a per-mask Local Sharpness slider resolves against —
/// the global Detail panel's own defaults, since there's no per-mask
/// radius/detail control to reuse. Shared by [`SharpenPass::for_local`] and
/// [`spatial_support`] so their gating can't drift apart.
const LOCAL_SHARPEN_RADIUS: f32 = 1.0;
const LOCAL_SHARPEN_DETAIL: f32 = 25.0;

/// Round the luma change once. Truncating the result per channel darkens
/// even a flat patch with a tiny negative correction. Stop one code before
/// a new black or white endpoint, keeping the RGB differences intact.
/// Already clipped channels can move inward, never further outward.
fn sharpen_bytes(rgb: &mut [u8], correction: f32) {
    let step = correction.round() as i16;
    if step == 0 {
        return;
    }
    let [r, g, b] = [rgb[0], rgb[1], rgb[2]];
    let delta = if step < 0 {
        step.max(-i16::from(r.min(g).min(b).saturating_sub(1)))
    } else {
        step.min(i16::from(254_u8.saturating_sub(r.max(g).max(b))))
    };
    for channel in rgb {
        *channel = (i16::from(*channel) + delta) as u8;
    }
}

/// The Detail-panel sharpening pass, resolved from settings + calibration at
/// one render's resolution: a **luma-only unsharp mask** over the final
/// display-referred RGBA. The high-pass is soft-knee compressed (halo
/// suppression) and blended back toward raw by `detail`; `masking` gates the
/// whole delta behind an edge mask built from the blurred luma's gradient.
struct SharpenPass {
    /// Unsharp-mask gain: `amount/100 · sharpen_scale`.
    gain: f32,
    /// Gaussian sigma at this render's resolution (full-res radius scaled by
    /// the render's downsample, clamped to [`MIN_SHARPEN_SIGMA`]).
    sigma: f32,
    /// Blend 0..=1 from the knee-compressed high-pass (0) to the raw one (1).
    detail: f32,
    /// Soft-knee width in display units ([`Calibration::sharpen_detail_knee`]).
    knee: f32,
    /// Edge-mask gradient threshold; `None` when masking is 0 (mask
    /// everywhere 1, and the smoothstep window would be degenerate at 0).
    mask_threshold: Option<f32>,
}

impl SharpenPass {
    /// The pass for the **photo render**: `None` when it's off (amount 0) or
    /// when this render's resolution puts the sigma below
    /// [`MIN_SHARPEN_SIGMA`] — a downsampled preview where full-res
    /// sharpening wouldn't survive the scaling anyway.
    fn for_render(
        s: &DevelopSettings,
        calib: &Calibration,
        working: &WorkingImage,
    ) -> Option<SharpenPass> {
        Self::resolve(&s.sharpen, calib, working).filter(|p| p.sigma >= MIN_SHARPEN_SIGMA)
    }

    /// The pass for the **mask overlay**: `None` only at amount 0; the sigma
    /// is clamped up to [`MIN_SHARPEN_SIGMA`] so the overlay stays computable
    /// (and useful) at any preview resolution.
    fn for_mask(
        s: &DevelopSettings,
        calib: &Calibration,
        working: &WorkingImage,
    ) -> Option<SharpenPass> {
        Self::resolve(&s.sharpen, calib, working).map(|mut p| {
            p.sigma = p.sigma.max(MIN_SHARPEN_SIGMA);
            p
        })
    }

    /// The pass for one mask's **local Sharpness** slider: a synthetic
    /// [`Sharpen`] at the global default radius/detail and no edge masking
    /// (there's no per-mask slider for those), amount taken from the mask.
    /// `None` at amount 0 or, like [`Self::for_render`], below
    /// [`MIN_SHARPEN_SIGMA`] at this render's resolution.
    fn for_local(amount: f32, calib: &Calibration, working: &WorkingImage) -> Option<SharpenPass> {
        let sh = crate::develop::Sharpen {
            amount,
            radius: LOCAL_SHARPEN_RADIUS,
            detail: LOCAL_SHARPEN_DETAIL,
            masking: 0.0,
        };
        Self::resolve(&sh, calib, working).filter(|p| p.sigma >= MIN_SHARPEN_SIGMA)
    }

    /// Shared resolution of settings + calibration into pass parameters, with
    /// the sigma left unclamped. The radius is expressed in full-resolution
    /// pixels, so it's scaled by the head's recorded downsample (a region
    /// render's *width* says nothing about its resolution).
    fn resolve(
        sh: &crate::develop::Sharpen,
        calib: &Calibration,
        working: &WorkingImage,
    ) -> Option<SharpenPass> {
        let sigma = sharpen_sigma(sh, working.downsample)?;
        let t = (sh.masking / 100.0).clamp(0.0, 1.0);
        Some(SharpenPass {
            gain: sh.amount / 100.0 * calib.sharpen_scale,
            sigma,
            detail: (sh.detail / 100.0).clamp(0.0, 1.0),
            knee: calib.sharpen_detail_knee.max(1e-3),
            // Quadratic slider response: early travel masks only the flattest
            // areas, matching Lightroom's gentle onset.
            mask_threshold: (t > 0.0).then_some(t * t * calib.sharpen_mask_gradient),
        })
    }

    /// The pass's working planes for `image`: its Rec.709 luma, the
    /// Gaussian-blurred luma, and the masking weights (`None` at masking 0 —
    /// weight 1 everywhere). Shared by the photo apply and the mask overlay.
    /// Returns `None` if cancelled.
    #[allow(clippy::type_complexity)]
    fn planes(
        &self,
        image: &RenderedImage,
        cancel: Option<&AtomicBool>,
    ) -> Option<(Vec<f32>, Vec<f32>, Option<Vec<f32>>)> {
        let (w, h) = (image.width, image.height);
        let luma: Vec<f32> = image
            .rgba
            .par_chunks_exact(4)
            .map(|px| {
                (0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32) / 255.0
            })
            .collect();
        let blurred = gaussian_blur(&luma, w, h, self.sigma, cancel)?;
        let weights = match self.mask_threshold {
            Some(t) => Some(self.mask_weights(&blurred, w, h, t, cancel)?),
            None => None,
        };
        Some((luma, blurred, weights))
    }

    /// Per-pixel sharpening weights in [0,1] from masking threshold `t`: the
    /// blurred luma's gradient magnitude through a soft threshold window, so
    /// the mask fades in around edges instead of switching hard. Returns
    /// `None` if cancelled.
    fn mask_weights(
        &self,
        blurred: &[f32],
        w: usize,
        h: usize,
        t: f32,
        cancel: Option<&AtomicBool>,
    ) -> Option<Vec<f32>> {
        let mut weights = vec![0.0f32; w * h];
        weights.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            if is_cancelled(cancel) {
                return;
            }
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(h - 1);
            for (x, wt) in row.iter_mut().enumerate() {
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(w - 1);
                let dx = blurred[y * w + x1] - blurred[y * w + x0];
                let dy = blurred[y1 * w + x] - blurred[y0 * w + x];
                let grad = (dx * dx + dy * dy).sqrt() * 0.5;
                *wt = smoothstep(0.5 * t, 1.5 * t, grad);
            }
        });
        if is_cancelled(cancel) {
            return None;
        }
        Some(weights)
    }

    /// Sharpen `image` in place: add the (masked, knee-compressed) luma
    /// high-pass equally to R, G and B — a luma-only move that leaves chroma
    /// differences untouched. Returns `None` if cancelled.
    fn apply(
        &self,
        image: &mut RenderedImage,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        let bounded =
            settings.process_version == crate::ProcessVersion::V2 && settings.bounded_sharpen;
        let w = image.width;
        let (luma, blurred, weights) = self.planes(image, cancel)?;
        image
            .rgba
            .par_chunks_mut(w * 4)
            .enumerate()
            .for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return;
                }
                for x in 0..w {
                    let i = y * w + x;
                    let hp = luma[i] - blurred[i];
                    // Soft-knee compression caps halo overshoot on strong
                    // edges; `detail` blends back toward the raw high-pass.
                    let soft = hp / (1.0 + hp.abs() / self.knee);
                    let hp = soft + (hp - soft) * self.detail;
                    let m = weights.as_ref().map_or(1.0, |ws| ws[i]);
                    let d = self.gain * m * hp * 255.0;
                    let rgb = &mut row[x * 4..x * 4 + 3];
                    if bounded {
                        sharpen_bytes(rgb, d);
                    } else if d != 0.0 {
                        for c in rgb {
                            *c = (*c as f32 + d).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            });
        if is_cancelled(cancel) {
            return None;
        }
        Some(())
    }

    /// The masking overlay: sharpening weights rendered as a grayscale image
    /// (white = sharpened, black = suppressed). Returns `None` if cancelled.
    fn mask_image(
        &self,
        image: &RenderedImage,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedImage> {
        let (w, h) = (image.width, image.height);
        let (_, _, weights) = self.planes(image, cancel)?;
        let rgba = match weights {
            Some(ws) => ws
                .iter()
                .flat_map(|&m| {
                    let v = (m * 255.0 + 0.5) as u8;
                    [v, v, v, 255]
                })
                .collect(),
            // Masking 0: everything is sharpened — solid white.
            None => [255, 255, 255, 255].repeat(w * h),
        };
        Some(RenderedImage {
            width: w,
            height: h,
            rgba,
        })
    }
}

/// The total neighborhood (in output pixels) the settings-dependent spatial
/// passes read at `downsample` — what a region render must over-render by for
/// its pixels to match a whole-frame render. Local passes act sequentially,
/// then global sharpening sees their output. Their supports add even if
/// some masks do not directly touch the requested area.
/// Both paths include the support of upstream manual noise reduction.
fn spatial_support(raw: &DecodedRaw, s: &DevelopSettings, downsample: usize) -> usize {
    if s.uses_float_sharpen() {
        return float_sharpen::support(s, downsample) + manual::support(raw, s, downsample);
    }
    let global = match sharpen_sigma(&s.sharpen, downsample) {
        Some(sigma) if sigma >= MIN_SHARPEN_SIGMA => gaussian_half_width(sigma) + 1,
        _ => 0,
    };
    let sigma = LOCAL_SHARPEN_RADIUS / downsample.max(1) as f32;
    let local = if sigma >= MIN_SHARPEN_SIGMA {
        let count = s
            .masks
            .iter()
            .filter(|m| m.opacity > 0. && m.adjustments.sharpness > 0.)
            .count();
        count * (gaussian_half_width(sigma) + 1)
    } else {
        0
    };
    global + local + manual::support(raw, s, downsample)
}

/// The sharpen pass's Gaussian sigma at `downsample` — the full-resolution
/// radius scaled to this render's resolution — or `None` when sharpening is
/// off. Shared by [`SharpenPass::resolve`] and [`spatial_support`] so their
/// gating can't drift apart.
fn sharpen_sigma(sh: &crate::develop::Sharpen, downsample: usize) -> Option<f32> {
    (sh.amount > 0.0).then(|| sh.radius / downsample.max(1) as f32)
}

/// Half-width of the Gaussian kernel [`gaussian_blur`] builds for `sigma`:
/// `ceil(3σ)`, so small preview sigmas stay cheap and full-res export sigmas
/// (≤3) stay bounded. [`spatial_support`] pads region renders by this, so the
/// two must stay in lockstep.
fn gaussian_half_width(sigma: f32) -> usize {
    (3.0 * sigma).ceil().max(1.0) as usize
}

/// Separable Gaussian blur of a single plane (clamped edges). Returns `None`
/// if cancelled.
fn gaussian_blur(
    src: &[f32],
    w: usize,
    h: usize,
    sigma: f32,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    let half = gaussian_half_width(sigma) as i64;
    let kernel: Vec<f32> = (-half..=half)
        .map(|k| (-((k * k) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let norm: f32 = kernel.iter().sum();
    let kernel: Vec<f32> = kernel.into_iter().map(|v| v / norm).collect();

    // Horizontal pass…
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return;
        }
        for (x, out) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for (k, wt) in kernel.iter().enumerate() {
                let xx = (x as i64 + k as i64 - half).clamp(0, w as i64 - 1) as usize;
                acc += src[y * w + xx] * wt;
            }
            *out = acc;
        }
    });
    if is_cancelled(cancel) {
        return None;
    }
    // …then vertical.
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return;
        }
        for (x, o) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for (k, wt) in kernel.iter().enumerate() {
                let yy = (y as i64 + k as i64 - half).clamp(0, h as i64 - 1) as usize;
                acc += tmp[yy * w + x] * wt;
            }
            *o = acc;
        }
    });
    if is_cancelled(cancel) {
        return None;
    }
    Some(out)
}

/// The profile-derived base look: every per-profile constant the pixel
/// pipeline consumes, resolved by one `match` so the profiles' differences
/// read side by side instead of scattering through `render_image`. Linear is
/// the all-neutral row (it bypasses the base look entirely); Monochrome is
/// the camera look plus a gray conversion.
struct BaseLook {
    /// Baseline exposure (EV), before the user's exposure slider.
    exposure_ev: f32,
    /// Base tone curve, applied display-referred inside the tone LUT.
    tone: Option<MonotoneSpline>,
    /// Base chroma gain (see [`Calibration::base_chroma`]).
    chroma: f32,
    /// Chroma-by-luma gains ([`Calibration::chroma_by_luma`]).
    chroma_by_luma: [f32; 4],
    /// WB trim `[r, b]` composed onto the effective multipliers. Camera only:
    /// Linear renders the camera's own neutrals untouched, and the Monochrome
    /// mixer weights were fitted without it (they absorb the cast instead).
    wb_trim: [f32; 2],
    /// Profile look matrix, composed onto camera→sRGB.
    look_matrix: Option<[[f32; 3]; 3]>,
    /// Highlight shoulder `[knee, softness]`; softness 0 disables.
    shoulder: [f32; 2],
    /// Monochrome channel-mixer weights (normalized to sum 1), composed onto
    /// camera→sRGB as a rank-1 matrix.
    mono: Option<[f32; 3]>,
}

impl DecodedRaw {
    /// V2 linear-light gain. Pass the resolved profile's exposure, including
    /// any monochrome compensation, once. Linear bypasses the entire look.
    /// File compensation never changes the user's slider or sensor samples.
    pub fn v2_exposure_gain(&self, settings: &DevelopSettings, profile_ev: f32) -> f32 {
        let look_ev = match settings.profile {
            Profile::Linear | Profile::Dcp(_) => 0.,
            Profile::Camera | Profile::Monochrome => profile_ev,
        };
        self.display_gain(settings.profile, look_ev + settings.exposure)
    }

    fn display_gain(&self, profile: Profile, base: f32) -> f32 {
        // Linear bypasses compensation and DCP applies its own file gain.
        if matches!(profile, Profile::Linear | Profile::Dcp(_)) {
            return 2.0f32.powf(base);
        }
        if let Some(ev) = self.dng_baseline_ev {
            let gain = 2.0f32.powf(base + ev);
            // An extreme signed rational can overflow or underflow the
            // multiplier. Ignore that tag as we do an invalid denominator.
            if gain.is_normal() {
                return gain;
            }
        }
        2.0f32.powf(base)
    }
}

impl BaseLook {
    fn for_profile(profile: Profile, calib: &Calibration) -> BaseLook {
        let camera = || BaseLook {
            exposure_ev: calib.base_exposure_ev,
            tone: Some(MonotoneSpline::new(&BASE_CURVE_XS, &calib.base_curve)),
            chroma: calib.base_chroma,
            chroma_by_luma: calib.chroma_by_luma,
            wb_trim: calib.wb_trim,
            look_matrix: Some(calib.look_matrix),
            shoulder: calib.exposure_shoulder,
            mono: None,
        };
        match profile {
            Profile::Camera => camera(),
            Profile::Monochrome => BaseLook {
                exposure_ev: calib.base_exposure_ev + calib.mono_exposure_offset_ev,
                wb_trim: [1.0, 1.0],
                mono: Some({
                    let w = calib.mono_weights;
                    let sum = (w[0] + w[1] + w[2]).max(1e-4);
                    [w[0] / sum, w[1] / sum, w[2] / sum]
                }),
                ..camera()
            },
            Profile::Linear | Profile::Dcp(_) => BaseLook {
                exposure_ev: 0.0,
                tone: None,
                chroma: 1.0,
                chroma_by_luma: [1.0; 4],
                wb_trim: [1.0, 1.0],
                look_matrix: None,
                shoulder: [1.0, 0.0],
                mono: None,
            },
        }
    }
}

/// Pipeline head at the selected resolution and reconstruction mode.
/// Returns `None` if `cancel` is tripped mid-flight.
fn build_working<const EDGE_AWARE: bool>(
    raw: &DecodedRaw,
    params: &RenderParams,
    cancel: Option<&AtomicBool>,
    calib: &Calibration,
    sampling: demosaic::GuideSampling,
    lens: Option<&crate::dng_opcodes::DngLensOpcodes>,
    // A native cache can lend its complete guide. Transfer ownership only
    // on success so cancellation during a camera fill leaves it available.
    guide: &mut Option<denoise::DenoisePlanes>,
) -> Option<WorkingImage> {
    let full_roi = roi(raw);
    let (mut x0, mut y0, mut rw, mut rh) = full_roi;
    // A region render shifts the origin and shrinks the extent; everything
    // downstream (demosaic sampling, downsampling, tail, geometry) is
    // unchanged, so the output is pixel-identical to the same rect of a
    // whole-frame render.
    if let Some((rx, ry, w, h)) = params.region {
        let (rx, ry, w, h) = clamp_region(rw, rh, rx, ry, w, h);
        x0 += rx;
        y0 += ry;
        rw = w;
        rh = h;
    }
    let ds = params.downsample.max(1);
    let out_w = (rw / ds).max(1);
    let out_h = (rh / ds).max(1);

    let frame = Frame::new(raw);
    let period = frame.cfa_period();

    // Edit-invariant full-roi denoise planes. Region heads retain the same
    // anchored planes as whole-frame heads, so NR adds no spatial padding.
    // Coarser block-average heads skip this full-resolution Detail operation.
    if ds == 1 && guide.is_none() {
        let block = 4usize.max(period);
        let balanced = (sampling == demosaic::GuideSampling::BalancedXTrans)
            .then(|| xtrans_guide::Tile::new(&frame, raw.metadata.iso));
        let c = raw.metadata.wb_coeffs;
        let g = if c[1] > 1e-6 { c[1] } else { 1.0 };
        let nr_wb = [(c[0] / g).clamp(0.1, 10.0), (c[2] / g).clamp(0.1, 10.0)];
        let sample_block = |mx: usize, my: usize| -> [f32; 3] {
            if sampling == demosaic::GuideSampling::Legacy {
                return frame.demosaic_block(mx, my, block);
            }
            // Use the last complete block to avoid masked margins.
            let (left, top, width, height) = full_roi;
            let x = mx.min(left + width.saturating_sub(block));
            let y = my.min(top + height.saturating_sub(block));
            if let Some(tile) = &balanced {
                return tile.sample(&frame, x, y);
            }
            frame.block_mean::<true>(x, y, width.min(block), height.min(block))
        };
        let mut built = denoise::DenoisePlanes::build(
            full_roi,
            nr_wb,
            calib,
            |mx, my| {
                let Some(op) = lens else {
                    return sample_block(mx, my);
                };
                let (left, top, width, height) = full_roi;
                let max_x = left + width.saturating_sub(1);
                let max_y = top + height.saturating_sub(1);
                let cx = mx as f64 + 2.0;
                let cy = my as f64 + 2.0;
                if op.warp.is_none() {
                    let g = op.vignette_gain(cx, cy);
                    return sample_block(mx, my).map(|v| v * g);
                }
                std::array::from_fn(|ch| {
                    let (ux, uy) = op.warp_source(cx, cy, ch);
                    let sx = (ux - 2.0).round().clamp(left as f64, max_x as f64) as usize;
                    let sy = (uy - 2.0).round().clamp(top as f64, max_y as f64) as usize;
                    sample_block(sx, sy)[ch] * op.vignette_gain(ux, uy)
                })
            },
            cancel,
        )?;
        built.set_noise_model(denoise::NoiseModel::estimate_mosaic(
            full_roi,
            raw.metadata.iso,
            frame.bayer,
            |x, y| frame.plane_at(x, y),
            |x, y| frame.signed_at(x, y),
        ));
        if frame.bayer && sampling != demosaic::GuideSampling::Legacy {
            let (left, top, width, height) = full_roi;
            let (rx_end, ry_end) = (left + width, top + height);
            let sample_nyq = |mx: usize, my: usize| -> f32 {
                let (sx, sy, vig) = match lens {
                    Some(op) => {
                        let (cx, cy) = (mx as f64 + 2.0, my as f64 + 2.0);
                        let (ux, uy) = if op.warp.is_some() {
                            op.warp_source(cx, cy, 1)
                        } else {
                            (cx, cy)
                        };
                        let x = (ux - 2.0).round().clamp(left as f64, (rx_end - 1) as f64) as usize;
                        let y = (uy - 2.0).round().clamp(top as f64, (ry_end - 1) as f64) as usize;
                        (x, y, op.vignette_gain(ux, uy))
                    }
                    None => (mx, my, 1.0),
                };
                let (mut sum, mut cnt) = (0.0f32, 0.0f32);
                for dy in 0..4 {
                    let y = sy + dy;
                    if y < top + 2 || y + 2 >= ry_end {
                        continue;
                    }
                    for dx in 0..4 {
                        let x = sx + dx;
                        if x < left + 2 || x + 2 >= rx_end || frame.plane_at(x, y) != 1 {
                            continue;
                        }
                        let a1 = denoise::moire::alternating_green(
                            frame.signed_at(x - 2, y - 2),
                            frame.signed_at(x - 1, y - 1),
                            frame.signed_at(x, y),
                            frame.signed_at(x + 1, y + 1),
                            frame.signed_at(x + 2, y + 2),
                        );
                        let a2 = denoise::moire::alternating_green(
                            frame.signed_at(x - 2, y + 2),
                            frame.signed_at(x - 1, y + 1),
                            frame.signed_at(x, y),
                            frame.signed_at(x + 1, y - 1),
                            frame.signed_at(x + 2, y - 2),
                        );
                        sum += a1.max(a2) * vig;
                        cnt += 1.0;
                    }
                }
                if cnt > 0.0 {
                    sum / cnt
                } else {
                    0.0
                }
            };
            let nyq = denoise::moire::build_plane(&built, raw.metadata.iso, sample_nyq, cancel)?;
            built.set_nyquist(nyq);
        }
        *guide = Some(built);
    }
    if is_cancelled(cancel) {
        return None;
    }

    let (src_x0, src_y0, src_w, src_h) = match lens {
        Some(op) => op.source_bounds(full_roi, (x0, y0, out_w, out_h), ds),
        None => (x0, y0, out_w, out_h),
    };
    let mut cam = vec![[0.0f32; 3]; src_w * src_h];
    if EDGE_AWARE && ds > 1 {
        demosaic::reduce(&frame, raw, (src_x0, src_y0, src_w), ds, &mut cam, cancel)?;
    } else if EDGE_AWARE {
        let noise = guide.as_ref().map_or_else(
            || denoise::NoiseModel::from_iso(raw.metadata.iso),
            |g| g.noise_model(),
        );
        demosaic::fill(
            &frame,
            raw,
            (src_x0, src_y0, src_w),
            noise,
            &mut cam,
            cancel,
        )?;
    } else {
        cam.par_chunks_mut(src_w).enumerate().for_each(|(oy, row)| {
            if is_cancelled(cancel) {
                return;
            }
            for (ox, px) in row.iter_mut().enumerate() {
                // Source camera RGB (linear, normalized). For non-Bayer CFAs the
                // block window grows to a full pattern period so every downsampled
                // pixel still sees all three colors.
                *px = if ds == 1 {
                    frame.demosaic_full_res(src_x0 + ox, src_y0 + oy)
                } else {
                    frame.demosaic_block(src_x0 + ox * ds, src_y0 + oy * ds, ds.max(period))
                };
            }
        });
    }
    if is_cancelled(cancel) {
        return None;
    }
    if let Some(op) = lens {
        op.apply_vignette(&mut cam, (src_x0, src_y0, src_w), ds, cancel)?;
        if op.warp.is_some() {
            cam = op.apply_warp(
                &cam,
                (src_x0, src_y0, src_w, src_h),
                (x0, y0, out_w, out_h),
                ds,
                cancel,
            )?;
        }
    }
    Some(WorkingImage {
        width: out_w,
        height: out_h,
        demosaic: demosaic::Head::Cached {
            params: *params,
            edge: EDGE_AWARE,
            sampling,
            lens: lens.is_some(),
        },
        downsample: ds,
        full_dims: ((full_roi.2 / ds).max(1), (full_roi.3 / ds).max(1)),
        origin: (
            (x0 - full_roi.0) as f32 / ds as f32,
            (y0 - full_roi.1) as f32 / ds as f32,
        ),
        cam,
        highlight_cache: Default::default(),
        haze_cache: Default::default(),
        preview_filter: Default::default(),
        denoise: guide.take(),
        ai_plate: None,
    })
}

/// Pipeline *tail* (settings-dependent): develop the linear camera-RGB
/// [`WorkingImage`] into the viewable sRGB image — white balance + exposure,
/// color-space, base profile, tone, color, then sharpening and geometry.
/// `trim` (output pixels, applied post-sharpen, pre-geometry) is how region
/// renders recover the requested rect after over-rendering by the spatial
/// passes' support (see [`CpuRenderer::render`]); whole-frame callers pass
/// `None`. Returns `None` if `cancel` is tripped mid-flight.
fn develop_working(
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    pipeline: &DisplayPipeline<'_>,
    trim: Option<(usize, usize, usize, usize)>,
    output: Option<&OutputTransform<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    let Some(mut image) = develop_display(
        working,
        raw,
        settings,
        pipeline,
        false,
        output::Target::single(output),
        cancel,
    )?
    else {
        return Ok(None);
    };
    if let Some((tx, ty, tw, th)) = trim {
        image = crop_rendered(image, tx, ty, tw, th);
    }
    Ok(Some(apply_geometry(
        image,
        raw.metadata.orientation,
        settings,
    )))
}

/// Clamp a requested region rect into a `(w, h)` extent: the origin is pulled
/// inside, the size shrunk to the space left. Shared by [`build_working`] and
/// the region pad/trim in [`CpuRenderer::render`], which must agree on the
/// clamped extent for the trim to recover exactly the unpadded output.
fn clamp_region(
    ext_w: usize,
    ext_h: usize,
    rx: usize,
    ry: usize,
    w: usize,
    h: usize,
) -> (usize, usize, usize, usize) {
    let rx = rx.min(ext_w.saturating_sub(1));
    let ry = ry.min(ext_h.saturating_sub(1));
    (rx, ry, (ext_w - rx).min(w), (ext_h - ry).min(h))
}

/// Copy the `(tx, ty, tw, th)` rect out of `image` (clamped to its bounds).
fn crop_rendered(
    image: RenderedImage,
    tx: usize,
    ty: usize,
    tw: usize,
    th: usize,
) -> RenderedImage {
    let tx = tx.min(image.width.saturating_sub(1));
    let ty = ty.min(image.height.saturating_sub(1));
    let tw = tw.min(image.width - tx);
    let th = th.min(image.height - ty);
    if (tx, ty, tw, th) == (0, 0, image.width, image.height) {
        return image;
    }
    let mut rgba = Vec::with_capacity(tw * th * 4);
    for y in ty..ty + th {
        let row = (y * image.width + tx) * 4;
        rgba.extend_from_slice(&image.rgba[row..row + tw * 4]);
    }
    RenderedImage {
        width: tw,
        height: th,
        rgba,
    }
}

/// One camera-pixel path shared by range-mask derivation and final output.
/// Full-resolution heads apply the settings-dependent denoise tail in
/// full-roi coordinates. Coarse V2 heads sample the filtered preview.
#[inline]
fn denoised_camera_pixel(
    working: &WorkingImage,
    denoise: &ManualNr<'_>,
    x: usize,
    y: usize,
) -> [f32; 3] {
    denoise.pixel(working, x, y)
}

#[inline]
fn ai_camera_pixel(
    working: &WorkingImage,
    settings: &DevelopSettings,
    x: usize,
    y: usize,
) -> [f32; 3] {
    let source = working.cam[y * working.width + x];
    let Some(plate) = &working.ai_plate else {
        return source;
    };
    if !settings.ai_denoise.requested() {
        return source;
    }
    let target = plate.sample(x, y);
    let amount = (settings.ai_denoise.amount / 100.0).clamp(0.0, 1.0);
    std::array::from_fn(|channel| source[channel] + (target[channel] - source[channel]) * amount)
}

/// Settings-dependent global develop math shared by the photo render and
/// pixel-aware mask coverage. Keeping it in one object guarantees Auto Mask
/// compares pixels from the same edit state the final render uses.
struct DisplayPipeline<'a> {
    calib: &'a Calibration,
    dcp: Option<crate::dcp::CameraTransform<'a>>,
    short_gains: Option<[f32; 3]>,
    wb: [f32; 3],
    exposure_gain: f32,
    look_ev: f32,
    working_space: color::WorkingSpace,
    cam2rgb: [[f32; 3]; 3],
    shoulder: [f32; 2],
    smooth_camera_highlights: bool,
    smooth_linear_highlights: bool,
    profile_tone: Option<profile_tone::HueCurve>,
    tone_lut: Option<[f32; TONE_LUT_SIZE]>,
    color_adjust: Option<ColorAdjust>,
    grade: Option<GradePass>,
}

impl<'a> DisplayPipeline<'a> {
    fn new(
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        renderer: &'a CpuRenderer,
    ) -> Result<Self> {
        // Shared by the display pass and range-mask coverage, including cached previews.
        let calib = &renderer.calibration;
        let mut look = BaseLook::for_profile(settings.profile, calib);
        // A renderer can retain its profile while undo or comparison shows
        // a built-in look. Use the neutral selected by that edit.
        let selected = renderer
            .dcp
            .as_deref()
            .filter(|_| matches!(settings.profile, Profile::Dcp(_)));
        let normalized = if crate::develop::uses_builtin_short_neutral(settings) {
            raw.as_shot_estimate.short_white.as_ref()
        } else {
            selected.and_then(|p| p.short_white.as_ref())
        };
        // Only the fixed SHORT neutral can feed the shared scene analysis.
        // XY gains belong to the selected profile and only affect Custom WB.
        let xy = selected
            .filter(|_| settings.profile_xy_white)
            .and_then(|p| p.xy_white.as_ref());
        let mut wb = effective_wb(raw, settings, calib, normalized, xy);
        let dcp = if let Profile::Dcp(id) = settings.profile {
            if settings.process_version != ProcessVersion::V2 {
                return Err(CoreError::Profile(
                    "A local camera profile requires V2.".into(),
                ));
            }
            let profile = selected.ok_or_else(|| {
                CoreError::Profile(
                    "The selected camera profile is unavailable. Select it again.".into(),
                )
            })?;
            // Keep the exact XY white at the calibrated label. Inverting
            // the neutral again would repeat an iterative CCT solve.
            let at_xy_label = xy.is_some_and(|white| {
                let (t, u) = white.estimate;
                let (temperature, tint) = calib.as_shot_wb_label(t, u);
                settings.white_balance == WhiteBalance::Custom { temperature, tint }
            });
            let custom = (matches!(settings.white_balance, WhiteBalance::Custom { .. })
                && !at_xy_label)
                .then_some(wb);
            let mut transform = profile.prepare(id, raw, custom)?;
            transform.configure_look(
                settings.dcp_highlights,
                settings.dcp_camera_boundary,
                settings.dcp_camera_tone.then_some(calib.exposure_shoulder),
            );
            Some(transform)
        } else {
            None
        };
        let creative = if let Some(look_id) = settings.creative_look {
            if settings.process_version != ProcessVersion::V2
                || !matches!(settings.profile, Profile::Dcp(_))
            {
                return Err(CoreError::Profile(
                    "A creative look requires V2 and a local camera profile.".into(),
                ));
            }
            let resolved = renderer
                .creative_look
                .as_deref()
                .filter(|r| r.id() == look_id)
                .ok_or_else(|| {
                    CoreError::Profile(
                        "The selected creative look is unavailable. Select it again.".into(),
                    )
                })?;
            Some(resolved.look())
        } else {
            None
        };
        let mut dcp = dcp;
        if let (Some(transform), Some(cl)) = (dcp.as_mut(), creative) {
            transform.attach_creative_look(&cl.table);
        }
        let mut creative_curve = creative.map(|cl| {
            let xs: Vec<f32> = cl.tone_curve.iter().map(|p| p[0]).collect();
            let ys: Vec<f32> = cl.tone_curve.iter().map(|p| p[1]).collect();
            MonotoneSpline::new(&xs, &ys)
        });
        // The profile's own curve always wins, even for a hand-edited recipe.
        let camera_tone =
            settings.dcp_camera_tone && dcp.as_ref().is_some_and(|p| !p.prepared.has_tone_curve());
        let mut profile_tone = None;
        let scene_tone = camera_tone && settings.dcp_scene_tone;
        if camera_tone && !scene_tone {
            let knots = if calib.base_curve == Calibration::default().base_curve {
                &crate::calibration::DCP_DEFAULT_BASE_CURVE
            } else {
                &calib.base_curve
            };
            let curve = MonotoneSpline::new(&BASE_CURVE_XS, knots);
            if settings.process_version == ProcessVersion::V2 && settings.dcp_preserve_hue {
                profile_tone = Some(profile_tone::HueCurve::new(&curve));
            } else {
                look.tone = Some(curve);
            }
        }
        wb[0] *= look.wb_trim[0];
        wb[2] *= look.wb_trim[1];
        let dehaze = if settings.uses_spatial_dehaze() {
            0.
        } else {
            settings.dehaze / 100.0
        };
        let dehaze_amount =
            (dehaze * Calibration::signed(calib.dehaze_strength, dehaze)).clamp(-0.9, 0.9);
        let base_chroma = look.chroma * (1.0 + calib.dehaze_chroma * dehaze);
        let look_ev = if camera_tone {
            calib.base_exposure_ev
        } else {
            look.exposure_ev
        };
        if let Some(transform) = dcp.as_mut().filter(|_| scene_tone) {
            let gain = raw.display_gain(settings.profile, look_ev);
            let dark = scene_black::darkest(raw, transform, gain);
            let black = crate::dcp::black(dark, raw.metadata.iso).map(|v| v / gain);
            let finish = creative_curve.take();
            transform.tone = Some(crate::dcp::CameraTone::new(black, |v| {
                finish.as_ref().map_or(v, |curve| curve.eval(v))
            }));
        }
        let exposure_gain = match settings.process_version {
            ProcessVersion::V1 => 2.0f32.powf(look_ev + settings.exposure),
            ProcessVersion::V2 => raw.display_gain(settings.profile, look_ev + settings.exposure),
        };
        // Camera and Monochrome stay in their calibrated sRGB primaries.
        let working_space = if settings.uses_wide_linear() {
            color::WorkingSpace::LinearProPhoto
        } else {
            color::WorkingSpace::LinearSrgb
        };
        let camera = working_space.camera_matrix(&raw.metadata.color_matrix);
        let mut cam2rgb = match &look.look_matrix {
            Some(matrix) => color::mat3_mul(matrix, &camera),
            None => camera,
        };
        if let Some(weights) = look.mono {
            cam2rgb = color::mat3_mul(&[weights, weights, weights], &cam2rgb);
        }
        let slider_tone = ToneCurve::from_settings(settings, calib);
        let has_sliders = creative_curve.is_some() || slider_tone.is_some() || dehaze_amount != 0.;
        let adjust = |mut value: f32| {
            if let Some(curve) = &creative_curve {
                value = curve.eval(value).clamp(0.0, 1.0);
            }
            if dehaze_amount != 0.0 {
                value = if dehaze_amount > 0.0 {
                    ((value - dehaze_amount) / (1.0 - dehaze_amount)).clamp(0.0, 1.0)
                } else {
                    value * (1.0 + dehaze_amount) - dehaze_amount
                };
                value = contrast_blend(value, calib.dehaze_contrast * dehaze);
            }
            if let Some(tone) = &slider_tone {
                value = tone.apply(value);
            }
            value
        };
        let tone_lut = if let Some(curve) = &mut profile_tone {
            if has_sliders {
                curve.compose(adjust);
            }
            None
        } else {
            (look.tone.is_some() || has_sliders).then(|| {
                std::array::from_fn(|i| {
                    let mut value = i as f32 / (TONE_LUT_SIZE - 1) as f32;
                    if let Some(spline) = &look.tone {
                        value = spline.eval(value).clamp(0.0, 1.0);
                    }
                    adjust(value)
                })
            })
        };
        let color_adjust =
            ColorAdjust::from_settings(settings, base_chroma, look.chroma_by_luma, calib);
        Ok(DisplayPipeline {
            calib,
            dcp,
            short_gains: normalized.map(|white| white.gains),
            wb,
            exposure_gain,
            look_ev,
            working_space,
            cam2rgb,
            shoulder: look.shoulder,
            smooth_camera_highlights: camera_white::enabled(settings),
            smooth_linear_highlights: settings.process_version == ProcessVersion::V2
                && settings.smooth_linear_highlights
                && settings.profile == Profile::Linear
                && working_space == color::WorkingSpace::LinearSrgb,
            profile_tone,
            tone_lut,
            color_adjust,
            grade: GradePass::from_grade(&settings.color_grade),
        })
    }

    #[inline]
    fn linear_rgb(&self, camera: [f32; 3]) -> [f32; 3] {
        self.linear_at_gain(camera, self.exposure_gain)
    }

    #[inline]
    fn linear_at_gain(&self, camera: [f32; 3], gain: f32) -> [f32; 3] {
        if let Some(dcp) = &self.dcp {
            return dcp.linear_with_gain(camera, gain);
        }
        // Wide Linear measures atmospheric light before exposure so a masked
        // EV change and a global EV change can use the same source field.
        let gain = if self.working_space == color::WorkingSpace::LinearProPhoto {
            1.
        } else {
            gain
        };
        let linear = [
            camera[0] * self.wb[0] * gain,
            camera[1] * self.wb[1] * gain,
            camera[2] * self.wb[2] * gain,
        ];
        color::mat3_apply(&self.cam2rgb, linear)
    }

    #[inline]
    fn finish_linear(
        &self,
        mut srgb: [f32; 3],
        scene: Option<&scene_mapping::Mapping>,
    ) -> [f32; 3] {
        if let Some(dcp) = &self.dcp {
            return dcp.encode_display(scene.map_or(srgb, |s| s.protect(srgb)));
        }
        srgb = crate::calibration::roll_highlights(srgb, self.shoulder);
        if let Some(scene) = scene {
            srgb = scene.protect(srgb);
        }
        if self.smooth_camera_highlights {
            return camera_white::encode(srgb);
        }
        if self.smooth_linear_highlights {
            return linear_white::encode(srgb);
        }
        self.working_space.encode_srgb(srgb)
    }

    #[inline]
    fn apply(
        &self,
        x: usize,
        y: usize,
        camera: [f32; 3],
        scene: Option<&scene_mapping::Mapping>,
        haze: Option<haze::Sample<'_>>,
    ) -> [f32; 3] {
        self.apply_at_gain(x, y, camera, scene, haze, self.exposure_gain)
    }

    #[inline]
    fn apply_at_gain(
        &self,
        x: usize,
        y: usize,
        camera: [f32; 3],
        scene: Option<&scene_mapping::Mapping>,
        haze: Option<haze::Sample<'_>>,
        gain: f32,
    ) -> [f32; 3] {
        let camera = scene.map_or(camera, |s| s.apply(x, y, camera));
        let rgb = self.linear_at_gain(camera, gain);
        let linear = haze.map_or(rgb, |h| h.linear(rgb));
        let display = self.adjust(self.finish_linear(linear, scene));
        haze.map_or(display, |h| h.display(display))
    }
    #[inline]
    fn adjust(&self, mut display: [f32; 3]) -> [f32; 3] {
        // Only the base profile curve preserves hue. The user's Dehaze,
        // Contrast and other tone controls still apply independently afterward.
        if let Some(curve) = &self.profile_tone {
            display = curve.apply(display);
        } else if let Some(lut) = &self.tone_lut {
            for channel in &mut display {
                *channel = lut[(*channel * (TONE_LUT_SIZE - 1) as f32 + 0.5) as usize];
            }
        }
        if let Some(adjustment) = &self.color_adjust {
            display = adjustment.apply(display);
        }
        if let Some(grade) = &self.grade {
            display = grade.apply(display);
        }
        display
    }
}

fn pre_local_pixels(
    working: &WorkingImage,
    settings: &DevelopSettings,
    denoise: Option<&ManualNr<'_>>,
    pipeline: &DisplayPipeline<'_>,
    scene: Option<&scene_mapping::Mapping>,
    haze: Option<&haze::Pass>,
) -> Vec<[f32; 3]> {
    (0..working.width * working.height)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % working.width, i / working.width);
            let cam = match denoise {
                Some(pass) => denoised_camera_pixel(working, pass, x, y),
                None => ai_camera_pixel(working, settings, x, y),
            };
            let sample = haze.map(|h| h.sample(x, y, 0.));
            if pipeline.working_space == color::WorkingSpace::LinearProPhoto {
                pipeline.wide_pixel(working, (x, y), cam, scene, sample, &[])
            } else {
                pipeline.apply(x, y, cam, scene, sample)
            }
        })
        .collect()
}

/// The display-referred develop before geometry, including sharpening.
/// The mask overlay reads exactly the same pre-global-sharpen pixels as
/// the photo render, including the effects of any local passes.
/// Returns `None` if `cancel` is tripped mid-flight.
fn develop_display(
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    pipeline: &DisplayPipeline<'_>,
    overlay: bool,
    output: output::Target<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    let Some(prepared) =
        mask_preview::Prepared::new(working, raw, settings, pipeline, None, cancel)
    else {
        return Ok(None);
    };
    render_prepared(&prepared, raw, settings, pipeline, overlay, output, cancel)
}

fn render_prepared(
    prepared: &mask_preview::Prepared<'_>,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    pipeline: &DisplayPipeline<'_>,
    overlay: bool,
    mut output: output::Target<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    let working = prepared.working;
    let out_w = working.width;
    let out_h = working.height;
    let calib = pipeline.calib;
    let locals = &prepared.locals;
    let scene = &prepared.scene;
    let haze = &prepared.haze;
    let Some(masks) = scene_mapping::MaskTone::prepare(
        working,
        raw,
        settings,
        pipeline.short_gains,
        locals,
        cancel,
    ) else {
        return Ok(None);
    };
    // Older sRGB recipes replace an already adjusted display pixel.
    // Current edits resolve Noise before any tone or color adjustments.
    let noise_first = pipeline.working_space == color::WorkingSpace::LinearProPhoto
        || (settings.process_version == ProcessVersion::V2 && settings.noise_before_local);
    let noise_masks = noise_first && locals.iter().any(|p| p.noise.is_some());
    let pixel = |ox: usize, oy: usize| {
        let cam = match &prepared.denoise {
            Some(pass) => denoised_camera_pixel(working, pass, ox, oy),
            None => ai_camera_pixel(working, settings, ox, oy),
        };
        let cam = if noise_masks {
            manual::blend_local(working, ox, oy, cam, locals)
        } else {
            cam
        };
        // Sum masked Dehaze in slider units before clamping. Local
        // noise and scene mapping must use the same transmission.
        let sample = haze.as_ref().map(|h| {
            let delta = locals
                .iter()
                .filter(|p| p.spatial_dehaze != 0.)
                .map(|p| p.spatial_dehaze * p.opacity * p.coverage[oy * out_w + ox])
                .sum();
            h.sample(ox, oy, delta)
        });
        let wide = pipeline.working_space == color::WorkingSpace::LinearProPhoto;
        // Keep unmasked sRGB previews out of the feather and local pass loop.
        if !wide && locals.is_empty() {
            return pipeline.apply(ox, oy, cam, scene.as_ref(), sample);
        }
        let develop = |cam| {
            let draw = |mapping: Option<&scene_mapping::Mapping>, local_ev: f32| {
                if wide {
                    pipeline.wide_pixel(working, (ox, oy), cam, mapping, sample, locals)
                } else {
                    let gain = if local_ev == 0. {
                        pipeline.exposure_gain
                    } else {
                        // Sum stops first, so equal and opposite edits leave
                        // even the calibrated gain and DNG baseline intact.
                        let ev = (settings.exposure + local_ev).clamp(-32., 32.);
                        raw.display_gain(settings.profile, pipeline.look_ev + ev)
                    };
                    pipeline.apply_at_gain(ox, oy, cam, mapping, sample, gain)
                }
            };
            if let Some(masks) = &masks {
                masks.render(oy * out_w + ox, raw, settings, draw)
            } else {
                draw(scene.as_ref(), 0.)
            }
        };
        let global = develop(cam);
        if wide {
            return global;
        }
        let mut disp = global;
        for pass in locals {
            let c = pass.coverage[oy * out_w + ox] * pass.opacity;
            if c > 0.0 {
                let legacy_noise = pass.noise.as_ref().filter(|_| !noise_first);
                if let Some(scene) = &pass.scene {
                    let local_cam = legacy_noise
                        .map_or(cam, |noise| denoised_camera_pixel(working, noise, ox, oy));
                    let local_disp = pipeline.apply(ox, oy, local_cam, Some(scene), sample);
                    // Preserve earlier mask contributions. At full
                    // coverage a lone local edit equals the global one.
                    disp = std::array::from_fn(|i| {
                        (disp[i] + (local_disp[i] - global[i]) * c).clamp(0., 1.)
                    });
                } else if let Some(noise) = legacy_noise {
                    let noise_cam = denoised_camera_pixel(working, noise, ox, oy);
                    let noise_disp = develop(noise_cam);
                    disp = std::array::from_fn(|i| disp[i] + (noise_disp[i] - disp[i]) * c);
                }
                disp = pass.apply(disp, c);
            }
        }

        disp
    };
    let neutral_luma = |y_lin: f32| {
        let wb = working.denoise.as_ref().map_or_else(
            || {
                let c = raw.metadata.wb_coeffs;
                let g = if c[1] > 1e-6 { c[1] } else { 1.0 };
                [(c[0] / g).clamp(0.1, 10.0), (c[2] / g).clamp(0.1, 10.0)]
            },
            |p| p.neutral_gains(),
        );
        let cam = [y_lin / wb[0], y_lin, y_lin / wb[1]];
        let rgb = if pipeline.working_space == color::WorkingSpace::LinearProPhoto {
            pipeline.wide_pixel(working, (0, 0), cam, None, None, &[])
        } else {
            pipeline.apply(0, 0, cam, None, None)
        };
        0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
    };
    if let Some(plan) =
        float_sharpen::plan(settings, raw, calib, working, locals, overlay, neutral_luma)
    {
        return float_sharpen::render(working, locals, plan, pixel, output, cancel);
    }

    // Standard edge detection and clipping limits depend on the channel
    // values. Keep them independent of the monitor or proof device.
    if output.convert.is_some()
        && !overlay
        && settings.process_version == ProcessVersion::V2
        && settings.sharpen_before_output
    {
        let global = SharpenPass::for_render(settings, calib, working);
        if global.is_some() || locals.iter().any(|p| p.sharpen.is_some()) {
            return output::sharpened(working, settings, locals, global, pixel, output, cancel);
        }
    }

    let mut rgba = vec![0u8; out_w * out_h * 4];
    let convert = output.convert;
    output
        .rows(&mut rgba, out_w, 0)
        .enumerate()
        .try_for_each_init(
            || output::Row::new(convert, out_w),
            |color_row, (oy, (row, original))| {
                if is_cancelled(cancel) {
                    return Ok(());
                }
                for (ox, px) in row.chunks_exact_mut(4).enumerate() {
                    color_row.push(ox, pixel(ox, oy), px);
                }
                color_row.finish(row, original)
            },
        )?;
    if is_cancelled(cancel) {
        return Ok(None);
    }

    let mut image = RenderedImage {
        width: out_w,
        height: out_h,
        rgba,
    };
    if sharpen_locals(&mut image, 0, locals, settings, cancel).is_none() {
        return Ok(None);
    }

    // Legacy recipes sharpen the converted bytes. Run the same passes on
    // their unconverted copy so the picker matches an unmanaged preview.
    if let Some(original) = output.original {
        if sharpen_locals(original, 0, locals, settings, cancel).is_none() {
            return Ok(None);
        }
        if let Some(pass) = SharpenPass::for_render(settings, calib, working) {
            if pass.apply(original, settings, cancel).is_none() {
                return Ok(None);
            }
        }
    }

    if overlay {
        return Ok(match SharpenPass::for_mask(settings, calib, working) {
            Some(pass) => pass.mask_image(&image, cancel),
            None => Some(RenderedImage {
                rgba: [0, 0, 0, 255].repeat(out_w * out_h),
                ..image
            }),
        });
    }
    if let Some(pass) = SharpenPass::for_render(settings, calib, working) {
        if pass.apply(&mut image, settings, cancel).is_none() {
            return Ok(None);
        }
    }
    Ok(Some(image))
}

fn sharpen_locals(
    image: &mut RenderedImage,
    offset: usize,
    locals: &[LocalPass<'_>],
    settings: &DevelopSettings,
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    // Each local pass sharpens the previous result, then blends by mask
    // coverage. Managed strips address the same whole-head coverage map.
    for pass in locals {
        if let Some(sharpen) = &pass.sharpen {
            let mut sharpened = image.clone();
            sharpen.apply(&mut sharpened, settings, cancel)?;
            for i in 0..image.width * image.height {
                let c = pass.coverage[offset + i] * pass.opacity;
                if c <= 0.0 {
                    continue;
                }
                for ch in 0..3 {
                    let base = image.rgba[i * 4 + ch] as f32;
                    let sharp = sharpened.rgba[i * 4 + ch] as f32;
                    image.rgba[i * 4 + ch] =
                        (base + (sharp - base) * c).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    if is_cancelled(cancel) {
        return None;
    }

    Some(())
}

/// The `CropAndGeometry` stage: orient (the photo's EXIF orientation, then the
/// user's override on top), then straighten + crop. Defaults are a no-op, so an
/// unedited, upright photo passes through untouched.
fn apply_geometry(
    image: RenderedImage,
    exif_orientation: crate::metadata::Orientation,
    settings: &DevelopSettings,
) -> RenderedImage {
    use crate::metadata::Orientation;

    let RenderedImage {
        mut width,
        mut height,
        mut rgba,
    } = image;

    // Effective orientation = EXIF, then the user override applied on top.
    for o in [Some(exif_orientation), settings.orientation]
        .into_iter()
        .flatten()
    {
        if o != Orientation::Normal {
            let (b, w, h) = crate::geometry::apply_orientation(&rgba, width, height, o);
            rgba = b;
            width = w;
            height = h;
        }
    }

    // Straighten + crop, skipped entirely for a full-frame, unrotated crop.
    if let Some(crop) = &settings.crop {
        if !crop.is_full_frame() {
            let (b, w, h) = crate::geometry::apply_crop_straighten(&rgba, width, height, crop);
            rgba = b;
            width = w;
            height = h;
        }
    }

    RenderedImage {
        width,
        height,
        rgba,
    }
}

fn apply_mask_geometry(
    rendered: RenderedMaskCoverage,
    exif_orientation: crate::metadata::Orientation,
    settings: &DevelopSettings,
) -> RenderedMaskCoverage {
    use crate::metadata::Orientation;

    let RenderedMaskCoverage {
        mut width,
        mut height,
        mut coverage,
    } = rendered;
    for orientation in [Some(exif_orientation), settings.orientation]
        .into_iter()
        .flatten()
    {
        if orientation != Orientation::Normal {
            let (values, next_width, next_height) =
                crate::geometry::apply_orientation_scalar(&coverage, width, height, orientation);
            coverage = values;
            width = next_width;
            height = next_height;
        }
    }
    if let Some(crop) = &settings.crop {
        if !crop.is_full_frame() {
            let (values, next_width, next_height) =
                crate::geometry::apply_crop_straighten_scalar(&coverage, width, height, crop);
            coverage = values;
            width = next_width;
            height = next_height;
        }
    }
    RenderedMaskCoverage {
        width,
        height,
        coverage,
    }
}

/// Describe the pipeline given current settings — which stages run, which are
/// stubs, and what each would do with these adjustments.
fn build_plan(settings: &DevelopSettings, calib: &Calibration) -> RenderPlan {
    use RenderStage::*;
    use StageStatus::*;

    let wb_note = match settings.white_balance {
        crate::develop::WhiteBalance::AsShot => "as-shot multipliers".to_string(),
        crate::develop::WhiteBalance::Custom { temperature, tint } => {
            format!("custom {temperature:.0}K tint {tint:+.0}")
        }
    };

    let steps = vec![
        RenderStep {
            stage: Decode,
            status: Implemented,
            note: "decode CFA mosaic from RAW".to_string(),
        },
        RenderStep {
            stage: LevelsNormalize,
            status: Implemented,
            note: "subtract black, scale to white level".to_string(),
        },
        RenderStep {
            stage: WhiteBalance,
            status: Implemented,
            note: wb_note,
        },
        RenderStep {
            stage: Demosaic,
            status: Implemented,
            note: if settings.uses_edge_demosaic() {
                "edge-aware reconstruction on Bayer and X-Trans".to_string()
            } else {
                "gradient-corrected linear MHC (full-res) / block-average (preview)".to_string()
            },
        },
        RenderStep {
            stage: NoiseReduction,
            status: Implemented,
            note: format!(
                "Color {:.1}, Luminance {:.1} ({})",
                denoise::effective_color_amount(settings.color_nr),
                denoise::effective_luma_amount(settings.luma_nr),
                match settings.process_version {
                    ProcessVersion::V1 => "full-resolution only",
                    ProcessVersion::V2 => "scale-aware preview and full resolution",
                }
            ),
        },
        RenderStep {
            stage: ColorSpaceTransform,
            status: Implemented,
            note: "camera native -> sRGB via color matrix".to_string(),
        },
        RenderStep {
            stage: CameraProfile,
            status: Implemented,
            note: match settings.profile {
                Profile::Camera => format!(
                    "camera base look: {:+.2}EV baseline + fitted base tone curve",
                    calib.base_exposure_ev
                ),
                Profile::Monochrome => format!(
                    "monochrome: camera base look {:+.2}EV + channel-mixer B&W",
                    calib.base_exposure_ev + calib.mono_exposure_offset_ev
                ),
                Profile::Linear => "linear: no base look".to_string(),
                Profile::Dcp(id) => format!("local camera profile {id} via linear ProPhoto"),
            },
        },
        RenderStep {
            stage: ToneAndContrast,
            status: Implemented,
            note: format!(
                "on profile: exposure {:+.2}EV; contrast {:+.0}/hi {:+.0}/sh {:+.0}/wh {:+.0}/bl {:+.0}",
                settings.exposure,
                settings.contrast,
                settings.highlights,
                settings.shadows,
                settings.whites,
                settings.blacks
            ),
        },
        RenderStep {
            stage: ColorAdjustments,
            status: Implemented,
            note: format!(
                "vibrance {:+.0}, saturation {:+.0}, dehaze {:+.0}",
                settings.vibrance, settings.saturation, settings.dehaze
            ),
        },
        RenderStep {
            stage: ColorGrading,
            status: Implemented,
            note: {
                let grade = &settings.color_grade;
                if grade.is_identity() {
                    "off".to_string()
                } else {
                    let active = [
                        grade.shadows,
                        grade.midtones,
                        grade.highlights,
                        grade.global,
                    ]
                    .iter()
                    .filter(|wheel| wheel.sat != 0.0 || wheel.luma != 0.0)
                    .count();
                    format!(
                        "active ({active} wheels), blending {:.0}, balance {:+.0}",
                        grade.blending, grade.balance
                    )
                }
            },
        },
        RenderStep {
            stage: Sharpen,
            status: Implemented,
            note: if settings.sharpen.amount > 0.0 {
                format!(
                    "luma unsharp mask: amount {:.0}, radius {:.1}, detail {:.0}, masking {:.0}",
                    settings.sharpen.amount,
                    settings.sharpen.radius,
                    settings.sharpen.detail,
                    settings.sharpen.masking
                )
            } else {
                "off (amount 0)".to_string()
            },
        },
        RenderStep {
            stage: CropAndGeometry,
            status: Implemented,
            note: {
                let crop_note = match &settings.crop {
                    Some(c) if !c.is_full_frame() => {
                        format!("crop {:.2}x{:.2} @ {:+.1}°", c.width, c.height, c.angle)
                    }
                    _ => "full frame".to_string(),
                };
                match settings.orientation {
                    Some(o) if o != crate::metadata::Orientation::Normal => {
                        format!("{crop_note}, orient {o:?}")
                    }
                    _ => crop_note,
                }
            },
        },
        RenderStep {
            stage: Output,
            status: Implemented,
            note: "sRGB gamma encode to 8-bit RGBA".to_string(),
        },
    ];

    RenderPlan { steps }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "render/local_noise_tests.rs"]
mod local_noise_tests;

#[cfg(test)]
#[path = "render/vibrance_tests.rs"]
mod vibrance_tests;
