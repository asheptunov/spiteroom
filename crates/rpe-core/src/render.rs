//! Render pipeline: turns a decoded RAW mosaic + [`DevelopSettings`] into a
//! viewable sRGB image. The stages, in order:
//!
//!   1. **Levels normalize** — subtract per-channel black, scale to white level.
//!   2. **White balance** — apply as-shot (or custom) multipliers.
//!   3. **Demosaic** — interpolate full RGB from the Bayer mosaic
//!      (gradient-corrected linear (MHC) at full res; block-averaged when
//!      downsampling for a fast preview).
//!   4. **Noise reduction** — full-resolution Color/Luminance Detail controls
//!      applied in camera space. The settings-free head retains full-roi
//!      quarter-resolution planes; the tail resolves amounts and optional
//!      stronger filtering before both range/auto-mask masks and final output.
//!   5. **Color space** — camera-native RGB → linear sRGB via the color matrix.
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
//! Tone and color operate on the gamma-encoded (display-referred) value; the
//! base profile means a default render is a deliberate camera-matched look, not
//! a passthrough.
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
use crate::develop::{ColorGrade, DevelopSettings, GradeWheel, Mask, Profile, WhiteBalance};
use crate::error::{CoreError, Result};
use crate::mask::{rasterize_coverage, rasterize_with_range, CoverageFrame, FrameSpace};
use crate::raw::DecodedRaw;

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
    /// `width * height * 4` bytes, row-major, RGBA, sRGB-encoded.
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
        let mut rgba = vec![0u8; self.rgba.len()];
        for (src, dst) in self.rgba.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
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
        RenderedImage {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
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

/// The demosaiced, resolution-reduced **linear camera-RGB** buffer — the
/// edit-invariant *head* of the pipeline (produced by
/// [`CpuRenderer::working_image`]).
///
/// It is the output of demosaic alone, *before* white balance / exposure /
/// color-space / tone / color, so it depends only on the RAW and the
/// [`RenderParams`] (resolution + optional region) — **never** on
/// [`DevelopSettings`]. That's what makes the live preview fast: callers
/// cache it per `(asset, downsample, region)` and re-run only the cheap
/// settings-dependent tail ([`CpuRenderer::render_working`]) on each edit,
/// skipping the expensive demosaic. The key is correct by construction —
/// [`CpuRenderer::working_image`] takes no `settings`, so if a future stage
/// ever needed one it could not compile without widening the key. (The GUI
/// caches per `(asset, downsample)`; it never sets a region.)
#[derive(Debug, Clone, PartialEq)]
pub struct WorkingImage {
    pub width: usize,
    pub height: usize,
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
    /// Full-roi quarter-resolution denoise planes for full-resolution heads.
    /// Amount-dependent filtering/application remains in the tail.
    denoise: Option<denoise::DenoisePlanes>,
    /// Optional full-resolution AI denoise plate, injected by the caller
    /// after the expensive head is cached.
    ai_plate: Option<AiPlate>,
}

impl WorkingImage {
    /// Read-only access to the linear camera-RGB head for auxiliary passes
    /// such as AI denoise plate generation.
    pub fn camera_rgb(&self) -> &[[f32; 3]] {
        &self.cam
    }
}

/// A cached, edit-invariant full-resolution linear camera-RGB denoise plate.
/// Values are quantized only to keep the cache compact and deterministic.
#[derive(Debug, Clone, PartialEq)]
pub struct AiPlate {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<[u16; 3]>,
}

impl AiPlate {
    pub fn new(width: usize, height: usize, rgb: Vec<[u16; 3]>) -> Option<Self> {
        (rgb.len() == width.saturating_mul(height)).then_some(Self { width, height, rgb })
    }

    #[inline]
    fn sample(&self, x: usize, y: usize) -> [f32; 3] {
        let x = x.min(self.width.saturating_sub(1));
        let y = y.min(self.height.saturating_sub(1));
        self.rgb[y * self.width + x].map(|value| value as f32 / 65535.0)
    }
}

/// Controls render resolution. A `downsample` of 1 renders the full active area
/// (gradient-corrected demosaic); ≥2 block-averages the mosaic for a fast,
/// artifact-free preview at 1/n resolution.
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
    /// The look/slider-response constants the pipeline renders with. The
    /// default is the committed Lightroom-parity fit; only the calibration
    /// fitter (`examples/calibrate.rs`) supplies anything else.
    pub calibration: Calibration,
}

impl Default for CpuRenderer {
    fn default() -> Self {
        CpuRenderer {
            histogram_bins: 256,
            calibration: Calibration::default(),
        }
    }
}

impl CpuRenderer {
    /// Build the edit-invariant [`WorkingImage`] head: demosaic the mosaic at
    /// `params`' resolution into normalized linear camera RGB. This is the
    /// expensive stage (it touches every photosite), so callers cache the result
    /// per `(asset, downsample)` and reuse it across edits. `cancel` (if set and
    /// tripped) abandons the work and returns `None`.
    pub fn working_image(
        &self,
        raw: &DecodedRaw,
        params: &RenderParams,
        cancel: Option<&AtomicBool>,
    ) -> Option<WorkingImage> {
        build_working(raw, params, cancel, &self.calibration)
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
    /// This is the cheap, settings-dependent *tail* re-run on every edit. Only
    /// `raw.metadata` is read (never the samples). `cancel` (if tripped) abandons
    /// the render and returns `None`.
    pub fn render_working(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedImage> {
        develop_working(working, raw, settings, &self.calibration, None, cancel)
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
        let image = develop_display(working, raw, settings, &self.calibration, cancel)?;
        let mask = match SharpenPass::for_mask(settings, &self.calibration, working) {
            Some(pass) => pass.mask_image(&image, cancel)?,
            // Amount 0: the pass is off, nothing would be sharpened.
            None => RenderedImage {
                rgba: [0, 0, 0, 255].repeat(image.width * image.height),
                ..image
            },
        };
        Some(apply_geometry(mask, raw.metadata.orientation, settings))
    }

    /// Render one mask's exact effective coverage against the cached working
    /// image. Pixel-dependent Auto Mask and range refinements use the same
    /// current pre-local display values as the photo render; geometry is then
    /// applied so the scalar result aligns with the final preview.
    ///
    /// `None` is reserved for cancellation. Callers validate any selected mask
    /// index before passing `mask`.
    pub fn render_mask_coverage(
        &self,
        working: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        mask: &Mask,
        cancel: Option<&AtomicBool>,
    ) -> Option<RenderedMaskCoverage> {
        let denoise = match (!settings.ai_denoise.enabled)
            .then_some(working.denoise.as_ref())
            .flatten()
        {
            Some(planes) => Some(denoise::DenoiseApply::prepare(
                planes,
                settings.color_nr,
                settings.luma_nr,
                &self.calibration,
                cancel,
            )?),
            None => None,
        };
        let pipeline = DisplayPipeline::new(raw, settings, &self.calibration);
        let pre_local = mask
            .coverage_needs_pixels()
            .then(|| pre_local_pixels(working, settings, denoise.as_ref(), &pipeline));
        if is_cancelled(cancel) {
            return None;
        }
        let opacity = mask.opacity.clamp(0.0, 1.0);
        let mut coverage =
            resolve_mask_coverage(mask, working, raw, settings, pre_local.as_deref());
        for value in &mut coverage {
            *value *= opacity;
        }
        let rendered = RenderedMaskCoverage {
            width: working.width,
            height: working.height,
            coverage,
        };
        Some(apply_mask_geometry(
            rendered,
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
        // The interactive path splits this into a cached head + per-edit tail;
        // here (one-shot / export) we just run both back to back, so the output
        // is byte-identical to rendering in a single fused pass. `None` is
        // unreachable without a cancel token.
        //
        // Spatial passes read a neighborhood, so a region render pads the
        // requested rect by their support and trims after the passes —
        // keeping region output pixel-identical to the same rect of a
        // whole-frame render. The pad decision lives here (not in
        // build_working) because it needs the settings, and the head must
        // stay settings-free for the GUI's edit-invariant cache.
        let pad = spatial_support(settings, params.downsample);
        let (params, trim) = match params.region {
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
        };
        let mut working =
            build_working(raw, &params, None, &self.calibration).expect("uncancelled render");
        if plate.is_some() && !self.set_ai_plate(&mut working, plate) {
            return Err(CoreError::Decode(
                "AI denoise plate dimensions do not match render".into(),
            ));
        }
        let image = develop_working(&working, raw, settings, &self.calibration, trim, None)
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
fn effective_wb(raw: &DecodedRaw, settings: &DevelopSettings, calib: &Calibration) -> [f32; 3] {
    let c = raw.metadata.wb_coeffs;
    let as_shot = [c[0], c[1], c[2]];
    match settings.white_balance {
        WhiteBalance::AsShot => as_shot,
        WhiteBalance::Custom { temperature, tint } => {
            let m = &raw.metadata.color_matrix;
            let (t0, tint0) = raw.as_shot_temp_tint();
            // What this white balance is *labeled* on the user's scale: our
            // model estimate corrected by the fitted estimator-vs-Lightroom
            // label bias. The user's setting is an offset from that label —
            // in mired (temp) and tint units — scaled by the fitted unit
            // gains and applied to the model's own anchor.
            let label_mired = 1e6 / t0 + calib.wb_temp_bias_mired;
            let label_tint = tint0 + calib.wb_tint_bias;
            let mired = (1e6 / t0) + calib.wb_temp_gain * (1e6 / temperature - label_mired);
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
        let mut sum = [0.0f32; 3];
        let mut cnt = [0u32; 3];
        for dy in 0..n {
            let y = y0 + dy;
            if y >= self.height {
                break;
            }
            for dx in 0..n {
                let x = x0 + dx;
                if x >= self.width {
                    break;
                }
                sum[self.plane_at(x, y)] += self.norm_at(x, y);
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
        ToneCurve::from_sliders(
            [s.contrast, s.highlights, s.shadows, s.whites, s.blacks],
            calib,
        )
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
struct ColorAdjust {
    /// Saturation slider's chroma factor (`1 + sign·scale·|v|^gamma`, fitted
    /// per-sign response) — constant per render, so computed once here.
    saturation_factor: f32,
    /// Vibrance factor *before* the per-pixel saturation weight:
    /// `sign·scale·|v|`. Zero when the slider is at rest.
    vibrance_coeff: f32,
    /// Exponent on the per-pixel `(1 − current saturation)` vibrance weight.
    vibrance_weight: f32,
    /// Base-profile chroma gain (from [`Calibration::base_chroma`]).
    chroma_gain: f32,
    /// Base-profile chroma-by-luma gains ([`Calibration::chroma_by_luma`]).
    chroma_by_luma: [f32; 4],
}

impl ColorAdjust {
    fn from_settings(
        s: &DevelopSettings,
        chroma_gain: f32,
        chroma_by_luma: [f32; 4],
        calib: &Calibration,
    ) -> Option<ColorAdjust> {
        ColorAdjust::from_sliders(s.saturation, s.vibrance, chroma_gain, chroma_by_luma, calib)
    }

    /// The adjustment for raw `saturation`/`vibrance` slider values (each
    /// -100..=100) — shared by the global sliders (which compose the profile's
    /// chroma terms) and per-mask local adjustments (which pass the neutral
    /// `1.0` / `[1.0; 4]`), so local color can never fork from the calibrated
    /// global math. `None` when everything is neutral.
    fn from_sliders(
        saturation: f32,
        vibrance: f32,
        chroma_gain: f32,
        chroma_by_luma: [f32; 4],
        calib: &Calibration,
    ) -> Option<ColorAdjust> {
        (saturation != 0.0 || vibrance != 0.0 || chroma_gain != 1.0 || chroma_by_luma != [1.0; 4])
            .then(|| {
                let sat = saturation / 100.0;
                let vib = vibrance / 100.0;
                ColorAdjust {
                    saturation_factor: 1.0
                        + sat.signum()
                            * Calibration::signed(calib.saturation_scale, sat)
                            * sat
                                .abs()
                                .powf(Calibration::signed(calib.saturation_gamma, sat)),
                    vibrance_coeff: vib.signum()
                        * Calibration::signed(calib.vibrance_scale, vib)
                        * vib.abs(),
                    vibrance_weight: calib.vibrance_sat_weight.max(0.0),
                    chroma_gain,
                    chroma_by_luma,
                }
            })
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
        let vib_f = if self.vibrance_coeff != 0.0 {
            let mx = rgb[0].max(rgb[1]).max(rgb[2]);
            let mn = rgb[0].min(rgb[1]).min(rgb[2]);
            let cur_sat = if mx > 1e-4 { (mx - mn) / mx } else { 0.0 };
            1.0 + self.vibrance_coeff * (1.0 - cur_sat).powf(self.vibrance_weight)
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
/// the matrix, so a [`LocalPass`] — which only ever sees display-referred
/// pixels, long after the matrix — cannot replay it. (That non-commutation is
/// why P1 deferred local WB entirely.) This is Lightroom's own model for local
/// temp/tint: a relative working-space channel gain, documented as a
/// divergence from the global Kelvin slider rather than an estimate of it.
///
/// The gains are normalized to preserve a neutral pixel's luma, so these
/// sliders shift color and never brightness — that stays Exposure's job.
fn local_wb_gains(temp: f32, tint: f32) -> [f32; 3] {
    let t = (temp / 100.0).clamp(-1.0, 1.0);
    let u = (tint / 100.0).clamp(-1.0, 1.0);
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

#[derive(Clone, Copy)]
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
/// coverage plus the mask's adjustments compiled into apply-ready form. The
/// tonal chain — exposure applied in linear light, then the shared
/// [`ToneCurve`] — folds into a single display-domain LUT sampled exactly
/// like the global one. (A linear gain commutes with the color matrix, so
/// applying exposure here matches the global slider except where the
/// highlight shoulder/clip engaged first.) Saturation/vibrance reuse
/// [`ColorAdjust`] with the profile terms neutral: masks *scope* the global
/// slider math, they never fork it.
struct LocalPass<'a> {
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
    /// Local Noise: prepared against this mask's own amount (`a.noise` for
    /// both color and luminance — there's no per-mask two-slider split).
    /// `None` when the slider is at rest *or* this render has no denoise
    /// planes (coarse/preview heads). Applied per-pixel like the LUT/color
    /// fields, but needs the camera pixel and (x, y), not just `disp`, so it
    /// is blended in by the caller before calling [`Self::apply`].
    noise: Option<denoise::DenoiseApply<'a>>,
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
        working: &'a WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        calib: &Calibration,
        pre_local: Option<&[[f32; 3]]>,
        cancel: Option<&AtomicBool>,
    ) -> Option<LocalPass<'a>> {
        let a = &m.adjustments;
        if a.is_identity() || m.opacity <= 0.0 {
            return None;
        }
        let tone = ToneCurve::from_sliders(
            [a.contrast, a.highlights, a.shadows, a.whites, a.blacks],
            calib,
        );
        // Dehaze is the global slider's own math (see `DisplayPipeline::new`),
        // not a local variant: it is a value-domain veil term plus a chroma
        // gain, so it folds into this LUT and into `ColorAdjust`'s already
        // parameterized `chroma_gain` exactly. Ordering matters for that
        // equivalence — globally, exposure is a linear gain applied *before*
        // the LUT and the LUT runs `look.tone → dehaze → slider tone`. Here
        // exposure is folded into the LUT's front and there is no base look,
        // so `exposure → dehaze → tone` reproduces the global order, and a
        // full-coverage mask matches the global slider bit for bit.
        let dehaze = a.dehaze / 100.0;
        let dehaze_amount =
            (dehaze * Calibration::signed(calib.dehaze_strength, dehaze)).clamp(-0.9, 0.9);
        let lut = (a.exposure != 0.0 || tone.is_some() || dehaze_amount != 0.0).then(|| {
            let gain = 2.0f32.powf(a.exposure);
            Box::new(std::array::from_fn(|i| {
                let v = i as f32 / (TONE_LUT_SIZE - 1) as f32;
                let mut v = if a.exposure != 0.0 {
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
            calib,
        );
        let sharpen = (a.sharpness > 0.0)
            .then(|| SharpenPass::for_local(a.sharpness, calib, working))
            .flatten();
        let noise = if a.noise > 0.0 {
            match (!settings.ai_denoise.enabled)
                .then_some(working.denoise.as_ref())
                .flatten()
            {
                Some(planes) => Some(denoise::DenoiseApply::prepare(
                    planes, a.noise, a.noise, calib, cancel,
                )?),
                None => None,
            }
        } else {
            None
        };
        let coverage = resolve_mask_coverage(m, working, raw, settings, pre_local);
        Some(LocalPass {
            coverage,
            opacity: m.opacity.clamp(0.0, 1.0),
            wb: (a.temp != 0.0 || a.tint != 0.0).then(|| local_wb_gains(a.temp, a.tint)),
            lut,
            sharpen,
            noise,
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
    fn apply(&self, image: &mut RenderedImage, cancel: Option<&AtomicBool>) -> Option<()> {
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
                    if d != 0.0 {
                        for c in &mut row[x * 4..x * 4 + 3] {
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
/// its pixels to match a whole-frame render. That's the global sharpening
/// pass (Gaussian kernel half-width, matching [`gaussian_blur`], plus one for
/// the masking gradient) *and* any mask's Local Sharpness, which reads the
/// same kind of neighborhood at [`LOCAL_SHARPEN_RADIUS`] regardless of the
/// mask's own coverage — the support is the larger of the two, 0 when neither
/// pass would run at this resolution (same gating as
/// [`SharpenPass::for_render`]/[`SharpenPass::for_local`]). A new spatial pass
/// adds its support here rather than inventing another region mechanism.
/// (Chroma NR Color/Luminance NR — global or per-mask — are region-safe by
/// construction: their planes cover the full roi — so they contribute
/// nothing.)
fn spatial_support(s: &DevelopSettings, downsample: usize) -> usize {
    let global = match sharpen_sigma(&s.sharpen, downsample) {
        Some(sigma) if sigma >= MIN_SHARPEN_SIGMA => gaussian_half_width(sigma) + 1,
        _ => 0,
    };
    let local = if s
        .masks
        .iter()
        .any(|m| m.opacity > 0.0 && m.adjustments.sharpness > 0.0)
    {
        let sigma = LOCAL_SHARPEN_RADIUS / downsample.max(1) as f32;
        if sigma >= MIN_SHARPEN_SIGMA {
            gaussian_half_width(sigma) + 1
        } else {
            0
        }
    } else {
        0
    };
    global.max(local)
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
            Profile::Linear => BaseLook {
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

/// Pipeline *head* (edit-invariant): demosaic the mosaic at `params`' resolution
/// into normalized linear camera RGB. Depends only on `(raw, params)` — no
/// [`DevelopSettings`] — which is exactly what lets a [`WorkingImage`] be cached
/// and reused across edits. Returns `None` if `cancel` is tripped mid-flight.
fn build_working(
    raw: &DecodedRaw,
    params: &RenderParams,
    cancel: Option<&AtomicBool>,
    calib: &Calibration,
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
    let denoise = if ds == 1 {
        let block = 4usize.max(period);
        let c = raw.metadata.wb_coeffs;
        let g = if c[1] > 1e-6 { c[1] } else { 1.0 };
        let nr_wb = [(c[0] / g).clamp(0.1, 10.0), (c[2] / g).clamp(0.1, 10.0)];
        Some(denoise::DenoisePlanes::build(
            full_roi,
            nr_wb,
            calib,
            |mx, my| frame.demosaic_block(mx, my, block),
            cancel,
        )?)
    } else {
        None
    };
    if is_cancelled(cancel) {
        return None;
    }

    let mut cam = vec![[0.0f32; 3]; out_w * out_h];
    cam.par_chunks_mut(out_w).enumerate().for_each(|(oy, row)| {
        if is_cancelled(cancel) {
            return;
        }
        for (ox, px) in row.iter_mut().enumerate() {
            // Source camera RGB (linear, normalized). For non-Bayer CFAs the
            // block window grows to a full pattern period so every downsampled
            // pixel still sees all three colors.
            *px = if ds == 1 {
                frame.demosaic_full_res(x0 + ox, y0 + oy)
            } else {
                frame.demosaic_block(x0 + ox * ds, y0 + oy * ds, ds.max(period))
            };
        }
    });
    if is_cancelled(cancel) {
        return None;
    }
    Some(WorkingImage {
        width: out_w,
        height: out_h,
        downsample: ds,
        full_dims: ((full_roi.2 / ds).max(1), (full_roi.3 / ds).max(1)),
        origin: (
            (x0 - full_roi.0) as f32 / ds as f32,
            (y0 - full_roi.1) as f32 / ds as f32,
        ),
        cam,
        denoise,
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
    calib: &Calibration,
    trim: Option<(usize, usize, usize, usize)>,
    cancel: Option<&AtomicBool>,
) -> Option<RenderedImage> {
    let mut image = develop_display(working, raw, settings, calib, cancel)?;
    if let Some(pass) = SharpenPass::for_render(settings, calib, working) {
        pass.apply(&mut image, cancel)?;
    }
    if let Some((tx, ty, tw, th)) = trim {
        image = crop_rendered(image, tx, ty, tw, th);
    }
    Some(apply_geometry(image, raw.metadata.orientation, settings))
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
/// full-roi coordinates; coarser heads have no prepared planes and pass
/// through their block-demosaiced camera pixel.
#[inline]
fn denoised_camera_pixel(
    working: &WorkingImage,
    denoise: &denoise::DenoiseApply<'_>,
    x: usize,
    y: usize,
) -> [f32; 3] {
    let cam = working.cam[y * working.width + x];
    debug_assert_eq!(working.downsample, 1);
    denoise.apply_relative(
        working.origin.0 as usize + x,
        working.origin.1 as usize + y,
        cam,
    )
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
    if !settings.ai_denoise.enabled {
        return source;
    }
    let target = plate.sample(x, y);
    let amount = (settings.ai_denoise.amount / 100.0).clamp(0.0, 1.0);
    std::array::from_fn(|channel| source[channel] + (target[channel] - source[channel]) * amount)
}

/// Settings-dependent global develop math shared by the photo render and
/// pixel-aware mask coverage. Keeping it in one object guarantees Auto Mask
/// compares pixels from the same edit state the final render uses.
struct DisplayPipeline {
    wb: [f32; 3],
    exposure_gain: f32,
    cam2rgb: [[f32; 3]; 3],
    shoulder: [f32; 2],
    tone_lut: Option<[f32; TONE_LUT_SIZE]>,
    color_adjust: Option<ColorAdjust>,
    grade: Option<GradePass>,
}

impl DisplayPipeline {
    fn new(raw: &DecodedRaw, settings: &DevelopSettings, calib: &Calibration) -> Self {
        let look = BaseLook::for_profile(settings.profile, calib);
        let mut wb = effective_wb(raw, settings, calib);
        wb[0] *= look.wb_trim[0];
        wb[2] *= look.wb_trim[1];
        let dehaze = settings.dehaze / 100.0;
        let dehaze_amount =
            (dehaze * Calibration::signed(calib.dehaze_strength, dehaze)).clamp(-0.9, 0.9);
        let base_chroma = look.chroma * (1.0 + calib.dehaze_chroma * dehaze);
        let exposure_gain = 2.0f32.powf(look.exposure_ev + settings.exposure);
        let camera = color::cam_to_srgb(&raw.metadata.color_matrix);
        let mut cam2rgb = match &look.look_matrix {
            Some(matrix) => color::mat3_mul(matrix, &camera),
            None => camera,
        };
        if let Some(weights) = look.mono {
            cam2rgb = color::mat3_mul(&[weights, weights, weights], &cam2rgb);
        }
        let slider_tone = ToneCurve::from_settings(settings, calib);
        let tone_lut =
            (look.tone.is_some() || slider_tone.is_some() || dehaze_amount != 0.0).then(|| {
                std::array::from_fn(|i| {
                    let mut value = i as f32 / (TONE_LUT_SIZE - 1) as f32;
                    if let Some(spline) = &look.tone {
                        value = spline.eval(value).clamp(0.0, 1.0);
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
                })
            });
        let color_adjust =
            ColorAdjust::from_settings(settings, base_chroma, look.chroma_by_luma, calib);
        DisplayPipeline {
            wb,
            exposure_gain,
            cam2rgb,
            shoulder: look.shoulder,
            tone_lut,
            color_adjust,
            grade: GradePass::from_grade(&settings.color_grade),
        }
    }

    #[inline]
    fn apply(&self, camera: [f32; 3]) -> [f32; 3] {
        let linear = [
            camera[0] * self.wb[0] * self.exposure_gain,
            camera[1] * self.wb[1] * self.exposure_gain,
            camera[2] * self.wb[2] * self.exposure_gain,
        ];
        let mut srgb = color::mat3_apply(&self.cam2rgb, linear);
        let [knee, softness] = self.shoulder;
        if softness > 0.0 {
            srgb = srgb.map(|value| {
                if value > knee {
                    knee + (value - knee) / (1.0 + softness * (value - knee))
                } else {
                    value
                }
            });
        }
        srgb = color::clip_highlights(srgb);
        let mut display = srgb.map(color::srgb_gamma);
        if let Some(lut) = &self.tone_lut {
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
    denoise: Option<&denoise::DenoiseApply<'_>>,
    pipeline: &DisplayPipeline,
) -> Vec<[f32; 3]> {
    match denoise {
        Some(pass) => (0..working.width * working.height)
            .map(|i| {
                pipeline.apply(denoised_camera_pixel(
                    working,
                    pass,
                    i % working.width,
                    i / working.width,
                ))
            })
            .collect(),
        None => (0..working.width * working.height)
            .map(|i| {
                pipeline.apply(ai_camera_pixel(
                    working,
                    settings,
                    i % working.width,
                    i / working.width,
                ))
            })
            .collect(),
    }
}

/// The display-referred develop up to (excluding) sharpening and geometry:
/// white balance + exposure, color-space, base profile, tone, color. The
/// cheap per-edit work; all the calibration-hot math lives in the helpers it
/// calls ([`effective_wb`], [`ToneCurve`], [`ColorAdjust`]). Split out so the
/// sharpen-mask overlay can develop the same pixels the photo render sees.
/// Returns `None` if `cancel` is tripped mid-flight.
fn develop_display(
    working: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    calib: &Calibration,
    cancel: Option<&AtomicBool>,
) -> Option<RenderedImage> {
    let out_w = working.width;
    let out_h = working.height;
    let denoise = match (!settings.ai_denoise.enabled)
        .then_some(working.denoise.as_ref())
        .flatten()
    {
        Some(planes) => Some(denoise::DenoiseApply::prepare(
            planes,
            settings.color_nr,
            settings.luma_nr,
            calib,
            cancel,
        )?),
        None => None,
    };

    let pipeline = DisplayPipeline::new(raw, settings, calib);

    // If any mask uses a range refinement or an Auto Mask brush stroke,
    // precompute the pre-local display-referred value per pixel so
    // `LocalPass::build` can gate coverage on it. Mirrors the `disp` computed
    // in the main loop below (up to, but not including, the local passes
    // themselves).
    let needs_pixels = settings.masks.iter().any(Mask::needs_pixels);
    let pre_local_disp: Option<Vec<[f32; 3]>> =
        needs_pixels.then(|| pre_local_pixels(working, settings, denoise.as_ref(), &pipeline));

    // Local-adjustment masks, rasterized to coverage over this render's
    // pixels. Rasterizing can be real work for full-res renders, so honor
    // cancellation between masks.
    let mut locals: Vec<LocalPass> = Vec::new();
    for m in &settings.masks {
        if is_cancelled(cancel) {
            return None;
        }
        if let Some(pass) = LocalPass::build(
            m,
            working,
            raw,
            settings,
            calib,
            pre_local_disp.as_deref(),
            cancel,
        ) {
            locals.push(pass);
        }
    }

    let mut rgba = vec![0u8; out_w * out_h * 4];
    rgba.par_chunks_mut(out_w * 4)
        .enumerate()
        .for_each(|(oy, row)| {
            if is_cancelled(cancel) {
                return;
            }
            macro_rules! develop_pixel {
                ($camera:expr, $x:expr, $pixel:expr) => {{
                    let cam = $camera;
                    let ox = $x;
                    let px = $pixel;
                    let mut disp = pipeline.apply(cam);
                    for pass in &locals {
                        let c = pass.coverage[oy * out_w + ox] * pass.opacity;
                        if c > 0.0 {
                            // Local Noise is an absolute replacement of this
                            // region's denoise strength (see `LocalAdjustments::noise`
                            // doc), so it blends the mask's own denoised pixel
                            // in by coverage rather than folding into the LUT
                            // math `pass.apply` runs below.
                            if let Some(noise) = &pass.noise {
                                let noise_cam = denoised_camera_pixel(working, noise, ox, oy);
                                let noise_disp = pipeline.apply(noise_cam);
                                disp = std::array::from_fn(|i| {
                                    disp[i] + (noise_disp[i] - disp[i]) * c
                                });
                            }
                            disp = pass.apply(disp, c);
                        }
                    }
                    px[0] = (disp[0] * 255.0 + 0.5) as u8;
                    px[1] = (disp[1] * 255.0 + 0.5) as u8;
                    px[2] = (disp[2] * 255.0 + 0.5) as u8;
                    px[3] = 255;
                }};
            }
            match denoise.as_ref() {
                Some(pass) => {
                    for ox in 0..out_w {
                        let cam = denoised_camera_pixel(working, pass, ox, oy);
                        develop_pixel!(cam, ox, &mut row[ox * 4..ox * 4 + 4]);
                    }
                }
                None => {
                    for ox in 0..out_w {
                        let cam = ai_camera_pixel(working, settings, ox, oy);
                        develop_pixel!(cam, ox, &mut row[ox * 4..ox * 4 + 4]);
                    }
                }
            }
        });
    if is_cancelled(cancel) {
        return None;
    }

    let mut image = RenderedImage {
        width: out_w,
        height: out_h,
        rgba,
    };
    // Local Sharpness is a whole-image spatial pass (unlike the per-pixel
    // fields `locals` already folded in above), so it runs as its own
    // post-pass here: sharpen a scratch copy at this mask's amount, then
    // blend it back in by coverage — same shape as the global capture-sharpen
    // pass in `develop_working`, just scoped and run one mask earlier.
    for pass in &locals {
        if let Some(sharpen) = &pass.sharpen {
            let mut sharpened = image.clone();
            sharpen.apply(&mut sharpened, cancel)?;
            for i in 0..out_w * out_h {
                let c = pass.coverage[i] * pass.opacity;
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

    Some(image)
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
            note: "gradient-corrected linear MHC (full-res) / block-average (preview)".to_string(),
        },
        RenderStep {
            stage: NoiseReduction,
            status: Implemented,
            note: format!(
                "Color {:.1}, Luminance {:.1} (full-resolution only)",
                denoise::effective_color_amount(settings.color_nr),
                denoise::effective_luma_amount(settings.luma_nr)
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
mod tests {
    use super::*;

    #[test]
    fn histogram_buckets_correctly() {
        // white_level 100, 8 bins => bin width 12.5.
        let samples = [0u16, 50, 99, 100, 200];
        let h = Histogram::from_samples(&samples, 100, 8);
        assert_eq!(h.total_samples, 5);
        assert_eq!(h.bins[0], 1); // 0
        assert_eq!(h.bins[4], 1); // 50 -> bin 4
                                  // 99, 100, 200 all clamp into the top bin (7).
        assert_eq!(h.bins[7], 3);
    }

    #[test]
    fn rendered_histogram_bins_channels_and_luma() {
        // Two pixels: pure black and pure white.
        let img = RenderedImage {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
        };
        let h = img.histogram(256);
        assert_eq!(h.r.iter().sum::<u32>(), 2);
        assert_eq!(h.r[0], 1, "black -> bin 0");
        assert_eq!(h.r[255], 1, "white -> top bin");
        assert_eq!(h.luma[0], 1);
        assert_eq!(h.luma[255], 1);

        // Pure red: R in the top bin, G/B at the bottom, luma ~ 0.2126*255 = 54.
        let red = RenderedImage {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255],
        };
        let h = red.histogram(256);
        assert_eq!(h.r[255], 1);
        assert_eq!(h.g[0], 1);
        assert_eq!(h.b[0], 1);
        assert_eq!(h.luma[54], 1);
        assert_eq!(h.rgb_peak(), 1);
    }

    fn solid(width: usize, height: usize, px: [u8; 4]) -> RenderedImage {
        let mut rgba = Vec::with_capacity(width * height * 4);
        for _ in 0..(width * height) {
            rgba.extend_from_slice(&px);
        }
        RenderedImage {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn clipping_overlay_all_white_highlight_is_solid_red() {
        let img = solid(2, 2, [255, 255, 255, 255]);
        let overlay = img.clipping_overlay(ClipModes {
            highlight: true,
            shadow: false,
        });
        assert_eq!(overlay.width, img.width);
        assert_eq!(overlay.height, img.height);
        for px in overlay.rgba.chunks_exact(4) {
            assert_eq!(px, &[255, 0, 0, (255.0 * CLIP_OVERLAY_ALPHA).round() as u8]);
        }

        // Shadow mode off (only) -> fully transparent, even though pixels are white.
        let overlay = img.clipping_overlay(ClipModes {
            highlight: false,
            shadow: true,
        });
        for px in overlay.rgba.chunks_exact(4) {
            assert_eq!(px, &[0, 0, 0, 0]);
        }
    }

    #[test]
    fn clipping_overlay_all_black_shadow_is_solid_blue() {
        let img = solid(2, 2, [0, 0, 0, 255]);
        let overlay = img.clipping_overlay(ClipModes {
            highlight: false,
            shadow: true,
        });
        for px in overlay.rgba.chunks_exact(4) {
            assert_eq!(px, &[0, 0, 255, (255.0 * CLIP_OVERLAY_ALPHA).round() as u8]);
        }

        // Highlight mode off (only) -> fully transparent, even though pixels are black.
        let overlay = img.clipping_overlay(ClipModes {
            highlight: true,
            shadow: false,
        });
        for px in overlay.rgba.chunks_exact(4) {
            assert_eq!(px, &[0, 0, 0, 0]);
        }
    }

    #[test]
    fn clipping_overlay_single_channel_highlight_uses_pinned_table_color() {
        // R clipped, G/B mid-tone: only R hits 255.
        let img = solid(1, 1, [255, 128, 64, 255]);
        let overlay = img.clipping_overlay(ClipModes {
            highlight: true,
            shadow: false,
        });
        let expected = HIGH_CLIP_COLORS[(0b100 - 1) as usize];
        assert_eq!(
            &overlay.rgba[..3],
            &expected[..],
            "R-only highlight clip must use the pinned table color"
        );
        assert_eq!(overlay.rgba[3], (255.0 * CLIP_OVERLAY_ALPHA).round() as u8);
    }

    #[test]
    fn clipping_overlay_two_channel_highlight_uses_pinned_table_color() {
        // R and G clipped, B mid-tone.
        let img = solid(1, 1, [255, 255, 0, 255]);
        let overlay = img.clipping_overlay(ClipModes {
            highlight: true,
            shadow: false,
        });
        let expected = HIGH_CLIP_COLORS[(0b110 - 1) as usize];
        assert_eq!(
            &overlay.rgba[..3],
            &expected[..],
            "R+G highlight clip must use the pinned table color"
        );
    }

    #[test]
    fn clipping_overlay_midtone_frame_is_fully_transparent() {
        let img = solid(3, 3, [128, 128, 128, 255]);
        let both = ClipModes {
            highlight: true,
            shadow: true,
        };
        let overlay = img.clipping_overlay(both);
        for px in overlay.rgba.chunks_exact(4) {
            assert_eq!(px, &[0, 0, 0, 0]);
        }
    }

    #[test]
    fn clip_summary_reports_per_end_channel_union() {
        // Pixel 0: R and B clip high (255), G mid-tone.
        // Pixel 1: G clips low (0), R/B mid-tone.
        let img = RenderedImage {
            width: 2,
            height: 1,
            rgba: vec![
                255, 128, 255, 255, // px0: R+B high
                128, 0, 128, 255, // px1: G low
            ],
        };
        let summary = img.clip_summary();
        assert_eq!(summary.high_channels, 0b101, "R+B high");
        assert_eq!(summary.low_channels, 0b010, "G low");
    }

    #[test]
    fn clipping_overlay_dimensions_match_source() {
        let img = solid(37, 5, [255, 0, 0, 255]);
        let overlay = img.clipping_overlay(ClipModes {
            highlight: true,
            shadow: true,
        });
        assert_eq!(overlay.width, img.width);
        assert_eq!(overlay.height, img.height);
        assert_eq!(overlay.rgba.len(), img.rgba.len());
    }

    #[test]
    fn plan_marks_implemented_and_planned() {
        let plan = build_plan(&DevelopSettings::default(), &Calibration::default());
        let implemented = plan
            .steps
            .iter()
            .filter(|s| s.status == StageStatus::Implemented)
            .count();
        // Every stage — including crop/geometry and full-resolution NR —
        // produces real output now.
        assert_eq!(implemented, RenderStage::pipeline().len());
        assert_eq!(plan.steps.len(), RenderStage::pipeline().len());
    }

    use crate::develop::Crop;
    use crate::metadata::{ImageMetadata, Orientation};

    const IDENTITY_CM: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    /// Build a synthetic RGGB raw with per-pixel sample values from `fill`.
    fn synth_raw(
        w: usize,
        h: usize,
        white: u32,
        wb: [f32; 4],
        active_area: Option<[u32; 4]>,
        fill: impl Fn(usize, usize) -> u16,
    ) -> DecodedRaw {
        let mut samples = vec![0u16; w * h];
        for y in 0..h {
            for x in 0..w {
                samples[y * w + x] = fill(x, y);
            }
        }
        let metadata = ImageMetadata {
            make: "synth".into(),
            model: "rggb".into(),
            lens: None,
            iso: None,
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: w as u32,
            height: h as u32,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 16,
            white_level: white,
            black_levels: vec![0.0; 4],
            wb_coeffs: wb,
            color_matrix: IDENTITY_CM,
            active_area,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        };
        DecodedRaw {
            metadata,
            width: w,
            height: h,
            samples,
            as_shot_estimate: Default::default(),
        }
    }

    fn render(raw: &DecodedRaw, settings: &DevelopSettings, params: &RenderParams) -> RenderOutput {
        CpuRenderer::default()
            .render(raw, settings, params)
            .unwrap()
    }

    #[test]
    fn produces_rgba_of_expected_dims() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
        let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        assert_eq!((out.image.width, out.image.height), (8, 8));
        assert_eq!(out.image.rgba.len(), 8 * 8 * 4);
        assert!(out.image.rgba.iter().skip(3).step_by(4).all(|&a| a == 255));
    }

    #[test]
    fn ai_plate_amount_zero_and_full_are_distinct_and_deterministic() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |x, y| {
            (200 + x as u16 * 17 + y as u16 * 11).min(999)
        });
        let renderer = CpuRenderer::default();
        let mut working = renderer
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let plate = AiPlate::new(8, 8, vec![[65535, 0, 0]; 64]).unwrap();
        assert!(renderer.set_ai_plate(&mut working, Some(plate)));
        let mut zero = DevelopSettings::default();
        zero.ai_denoise.enabled = true;
        zero.ai_denoise.amount = 0.0;
        let mut full = zero.clone();
        full.ai_denoise.amount = 100.0;
        let mut half = zero.clone();
        half.ai_denoise.amount = 50.0;
        let mut no_plate = DevelopSettings::default();
        no_plate.ai_denoise.enabled = true;
        no_plate.ai_denoise.amount = 0.0;
        let base = renderer
            .render_working(&working, &raw, &no_plate, None)
            .unwrap();
        let at_zero = renderer
            .render_working(&working, &raw, &zero, None)
            .unwrap();
        let at_full = renderer
            .render_working(&working, &raw, &full, None)
            .unwrap();
        let at_half = renderer
            .render_working(&working, &raw, &half, None)
            .unwrap();
        assert_eq!(base, at_zero);
        assert_ne!(at_zero, at_full);
        assert_ne!(at_half, at_zero);
        assert_ne!(at_half, at_full);
        assert_eq!(
            at_half,
            renderer
                .render_working(&working, &raw, &half, None)
                .unwrap()
        );
    }

    #[test]
    fn default_full_render_matches_the_pre_denoise_slider_bytes() {
        // This digest and the collision-resistant spot checks were recorded
        // before #227 moved automatic Color NR out of the cached head. They
        // pin the untouched DevelopSettings::default() output independently
        // of any same-code fresh-vs-cached comparison after the refactor.
        let raw = synth_raw(24, 20, 4095, [2.0, 1.0, 1.45, 1.0], None, |x, y| {
            let base = 280 + ((x * 173 + y * 97 + x * y * 19) % 2600);
            let speckle = ((x * 41 + y * 67 + x * y * 11) % 181) as i32 - 90;
            let value = match (x % 2, y % 2) {
                (0, 0) => base as i32 + speckle,
                (1, 1) => base as i32 - speckle,
                _ => base as i32,
            };
            value.clamp(0, 4095) as u16
        });
        let image = render(&raw, &DevelopSettings::default(), &RenderParams::full()).image;
        let digest = image
            .rgba
            .iter()
            .fold(0xcbf29ce484222325u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
            });
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            image.rgba[(y * image.width + x) * 4..][..4]
                .try_into()
                .unwrap()
        };
        assert_eq!(
            (
                digest,
                [pixel(0, 0), pixel(7, 5), pixel(13, 11), pixel(23, 19)]
            ),
            (
                10_783_494_936_781_902_025,
                [
                    [198, 0, 199, 255],
                    [255, 238, 255, 255],
                    [243, 0, 226, 255],
                    [245, 0, 222, 255],
                ],
            )
        );
    }

    #[test]
    fn region_render_matches_the_same_rect_of_a_full_render() {
        // Non-uniform content so a mislocated region couldn't pass by luck.
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (100 + x * 37 + y * 53) as u16
        });
        let full = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        let (rx, ry, rw, rh) = (5, 3, 7, 9);
        let region = render(
            &raw,
            &DevelopSettings::default(),
            &RenderParams::for_region(rx, ry, rw, rh),
        );
        assert_eq!((region.image.width, region.image.height), (rw, rh));
        for y in 0..rh {
            for x in 0..rw {
                let f = ((ry + y) * full.image.width + rx + x) * 4;
                let r = (y * rw + x) * 4;
                assert_eq!(
                    full.image.rgba[f..f + 4],
                    region.image.rgba[r..r + 4],
                    "pixel ({x},{y}) differs from the full render"
                );
            }
        }
    }

    #[test]
    fn region_is_clamped_to_the_roi() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
        let out = render(
            &raw,
            &DevelopSettings::default(),
            &RenderParams::for_region(6, 6, 100, 100),
        );
        assert_eq!((out.image.width, out.image.height), (2, 2));
    }

    #[test]
    fn crop_changes_output_dims() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
        let settings = DevelopSettings {
            crop: Some(Crop {
                x: 0.25,
                y: 0.0,
                width: 0.5,
                height: 1.0,
                angle: 0.0,
            }),
            ..Default::default()
        };
        let out = render(&raw, &settings, &RenderParams::full());
        assert_eq!((out.image.width, out.image.height), (4, 8));
    }

    #[test]
    fn orientation_override_swaps_dims() {
        // A 90° override turns an 8x4 render into 4x8.
        let raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 250);
        let settings = DevelopSettings {
            orientation: Some(Orientation::Rotate90),
            ..Default::default()
        };
        let out = render(&raw, &settings, &RenderParams::full());
        assert_eq!((out.image.width, out.image.height), (4, 8));
    }

    #[test]
    fn exif_orientation_is_applied_by_default() {
        // EXIF orientation alone (no edits) must orient the output: an 8x4 sensor
        // shot at Rotate90 renders upright as 4x8.
        let mut raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 250);
        raw.metadata.orientation = Orientation::Rotate90;
        let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        assert_eq!((out.image.width, out.image.height), (4, 8));
    }

    use crate::develop::{
        BrushStroke, ColorGrade, CombineOp, GradeWheel, LocalAdjustments, Mask, MaskComponent,
        MaskGeometry, RangeChannel, RangeMask, StrokePoint,
    };

    /// A hard-edged giant dot (radius 2× the long edge): full `1.0` coverage
    /// over any frame, carrying `adjustments`.
    fn full_mask(adjustments: LocalAdjustments) -> Mask {
        Mask {
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![StrokePoint {
                        pos: [0.5, 0.5],
                        pressure: 1.0,
                    }],
                    size: 2.0,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: false,
                }],
            })],
            adjustments,
            invert: false,
            opacity: 1.0,
        }
    }

    #[test]
    fn full_coverage_mask_reproduces_the_global_tone_and_color_sliders() {
        // The #83 equivalence discipline, extended to masks: a mask covering
        // every pixel whose adjustments equal the global sliders must render
        // **byte-identically** — same ToneCurve LUT, same ColorAdjust, same
        // sampling, just scoped by coverage. Linear profile so no base-look
        // chroma/tone terms complicate the comparison.
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (80 + x * 23 + y * 31) as u16
        });
        let adj = LocalAdjustments {
            contrast: 30.0,
            highlights: -20.0,
            shadows: 25.0,
            whites: 10.0,
            blacks: -15.0,
            saturation: 20.0,
            vibrance: -10.0,
            ..Default::default()
        };
        let mut global = linear_settings();
        global.contrast = adj.contrast;
        global.highlights = adj.highlights;
        global.shadows = adj.shadows;
        global.whites = adj.whites;
        global.blacks = adj.blacks;
        global.saturation = adj.saturation;
        global.vibrance = adj.vibrance;
        let mut masked = linear_settings();
        masked.masks = vec![full_mask(adj)];
        let a = render(&raw, &global, &RenderParams::full());
        let b = render(&raw, &masked, &RenderParams::full());
        assert_eq!(a.image.rgba, b.image.rgba);
    }

    #[test]
    fn full_coverage_grade_mask_reproduces_the_global_wheels() {
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (80 + x * 23 + y * 31) as u16
        });
        let grade = ColorGrade {
            shadows: GradeWheel {
                hue: 205.0,
                sat: 55.0,
                luma: -8.0,
            },
            midtones: GradeWheel {
                hue: 30.0,
                sat: 18.0,
                luma: 5.0,
            },
            highlights: GradeWheel {
                hue: 42.0,
                sat: 48.0,
                luma: 10.0,
            },
            global: GradeWheel {
                hue: 310.0,
                sat: 7.0,
                luma: 0.0,
            },
            blending: 35.0,
            balance: 12.0,
        };
        let mut global = linear_settings();
        global.color_grade = grade;
        let mut masked = linear_settings();
        masked.masks = vec![full_mask(LocalAdjustments {
            color_grade: grade,
            ..Default::default()
        })];
        let global = render(&raw, &global, &RenderParams::full());
        let masked = render(&raw, &masked, &RenderParams::full());
        assert_eq!(global.image.rgba, masked.image.rgba);
    }

    #[test]
    fn inert_grade_hue_keeps_render_bytes_unchanged() {
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (80 + x * 23 + y * 31) as u16
        });
        let base = render(&raw, &linear_settings(), &RenderParams::full());
        let mut spun = linear_settings();
        spun.color_grade.shadows.hue = 217.0;
        spun.color_grade.midtones.hue = 81.0;
        spun.color_grade.highlights.hue = 33.0;
        spun.color_grade.global.hue = 295.0;
        spun.color_grade.blending = 95.0;
        spun.color_grade.balance = -70.0;
        let out = render(&raw, &spun, &RenderParams::full());
        assert_eq!(base.image.rgba, out.image.rgba);
    }

    #[test]
    fn grade_pass_preserves_endpoints_and_tint_luma() {
        let pass = GradePass::from_grade(&ColorGrade {
            shadows: GradeWheel {
                hue: 205.0,
                sat: 100.0,
                luma: -100.0,
            },
            midtones: GradeWheel {
                hue: 30.0,
                sat: 100.0,
                luma: 100.0,
            },
            highlights: GradeWheel {
                hue: 75.0,
                sat: 100.0,
                luma: -100.0,
            },
            global: GradeWheel {
                hue: 310.0,
                sat: 100.0,
                luma: 100.0,
            },
            ..Default::default()
        })
        .unwrap();
        assert_eq!(pass.apply([0.0; 3]), [0.0; 3]);
        assert_eq!(pass.apply([1.0; 3]), [1.0; 3]);

        let tint_only = GradePass::from_grade(&ColorGrade {
            global: GradeWheel {
                hue: 215.0,
                sat: 100.0,
                luma: 0.0,
            },
            ..Default::default()
        })
        .unwrap();
        let input = [0.5; 3];
        let out = tint_only.apply(input);
        assert!(
            (display_luma(out) - display_luma(input)).abs() <= 1e-3,
            "{input:?} -> {out:?}"
        );
    }

    #[test]
    fn grade_band_weights_respond_to_blending_and_balance() {
        let shadow = |blending| {
            GradePass::from_grade(&ColorGrade {
                shadows: GradeWheel {
                    hue: 200.0,
                    sat: 100.0,
                    ..Default::default()
                },
                blending,
                ..Default::default()
            })
            .unwrap()
        };
        let hard = shadow(0.0);
        assert_ne!(hard.apply([0.1; 3]), [0.1; 3]);
        assert_eq!(hard.apply([0.9; 3]), [0.9; 3]);
        let broad_delta = {
            let out = shadow(100.0).apply([0.5; 3]);
            (out[0] - 0.5).abs() + (out[1] - 0.5).abs() + (out[2] - 0.5).abs()
        };
        let hard_delta = {
            let out = hard.apply([0.5; 3]);
            (out[0] - 0.5).abs() + (out[1] - 0.5).abs() + (out[2] - 0.5).abs()
        };
        assert!(
            broad_delta > hard_delta + 0.01,
            "{broad_delta} <= {hard_delta}"
        );

        let highlight_delta = |balance| {
            let pass = GradePass::from_grade(&ColorGrade {
                highlights: GradeWheel {
                    hue: 35.0,
                    sat: 100.0,
                    ..Default::default()
                },
                blending: 0.0,
                balance,
                ..Default::default()
            })
            .unwrap();
            let out = pass.apply([0.55; 3]);
            (out[0] - 0.55).abs() + (out[1] - 0.55).abs() + (out[2] - 0.55).abs()
        };
        assert!(
            highlight_delta(100.0) > highlight_delta(0.0) + 0.01,
            "positive balance should give highlights more reach"
        );
    }

    #[test]
    fn full_coverage_dehaze_mask_reproduces_the_global_slider() {
        // Dehaze is a value-domain veil term plus a chroma gain, not a spatial
        // op, so scoping it to a mask must be *exact*, not approximate: a mask
        // covering every pixel has to render byte-identically to the global
        // slider. Both signs — the positive and negative veil branches are
        // separate code paths, and only the positive one clamps.
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (80 + x * 23 + y * 31) as u16
        });
        for amount in [40.0, -40.0] {
            let mut global = linear_settings();
            global.dehaze = amount;
            let mut masked = linear_settings();
            masked.masks = vec![full_mask(LocalAdjustments {
                dehaze: amount,
                ..Default::default()
            })];
            let a = render(&raw, &global, &RenderParams::full());
            let b = render(&raw, &masked, &RenderParams::full());
            assert_eq!(
                a.image.rgba, b.image.rgba,
                "local dehaze {amount:+} diverged from the global slider"
            );
        }
    }

    #[test]
    fn local_color_sliders_change_only_the_covered_region() {
        // Temp/Tint/Hue have no global counterpart to compare against (see
        // `local_wb_gains`), so the contract they *do* have to meet is
        // containment: they change covered pixels and leave the rest of the
        // frame byte-identical to a render with no mask at all.
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (300 + x * 37 + y * 13) as u16
        });
        let base = render(&raw, &linear_settings(), &RenderParams::full());
        let mut masked = linear_settings();
        // A linear gradient running right-to-left: coverage clamps to 1 at and
        // past `end` and to 0 at and before `start`, so this is full coverage
        // at the left edge, ramping to none by a third of the way across —
        // leaving the right edge firmly outside any falloff.
        masked.masks = vec![Mask {
            components: vec![MaskComponent::new(MaskGeometry::Linear {
                start: [0.33, 0.5],
                end: [0.0, 0.5],
            })],
            adjustments: LocalAdjustments {
                temp: 60.0,
                tint: -40.0,
                hue: 35.0,
                ..Default::default()
            },
            invert: false,
            opacity: 1.0,
        }];
        let out = render(&raw, &masked, &RenderParams::full());
        let stride = out.image.width * 4;

        // Covered: the leftmost column must have moved.
        let left_changed = (0..out.image.height).any(|y| {
            base.image.rgba[y * stride..y * stride + 3]
                != out.image.rgba[y * stride..y * stride + 3]
        });
        assert!(left_changed, "local temp/tint/hue changed nothing");

        // Uncovered: the rightmost column must be untouched.
        for y in 0..out.image.height {
            let x0 = y * stride + (out.image.width - 1) * 4;
            assert_eq!(
                base.image.rgba[x0..x0 + 4],
                out.image.rgba[x0..x0 + 4],
                "row {y}: local color leaked outside the mask"
            );
        }
    }

    /// A hard-edged Rect mask covering the right half of the frame
    /// (`x >= width/2`), feather 0 — the containment fixture shared by the
    /// Local Sharpness and Local Noise tests below.
    fn right_half_mask(adjustments: LocalAdjustments) -> Mask {
        Mask {
            components: vec![MaskComponent::new(MaskGeometry::Rect {
                min: [0.5, 0.0],
                max: [1.0, 1.0],
                feather: 0.0,
            })],
            adjustments,
            invert: false,
            opacity: 1.0,
        }
    }

    #[test]
    fn local_sharpness_only_affects_the_covered_half_and_sharpens_its_edge() {
        // Local Sharpness is a whole-image spatial pass blended back in by
        // coverage, unlike the per-pixel color/tone masks above — so the
        // contract to prove is the same containment plus the classic
        // unsharp-mask signature (overshoot) actually landing on the covered
        // side. Global sharpen off so only the local pass is in play.
        let raw = step_raw(); // step edge at x = 12 of a 24-wide frame
        let mut settings = linear_settings();
        settings.sharpen = Sharpen {
            amount: 0.0,
            ..Default::default()
        };
        let base = render(&raw, &settings, &RenderParams::full()).image;

        let mut masked = settings.clone();
        masked.masks = vec![right_half_mask(LocalAdjustments {
            sharpness: 100.0,
            ..Default::default()
        })];
        let out = render(&raw, &masked, &RenderParams::full()).image;

        // Uncovered (dark, left) half is untouched, including the pixels
        // right up to the mask's own hard edge.
        for y in 0..out.height {
            for x in 0..12 {
                let i = (y * out.width + x) * 4;
                assert_eq!(
                    base.rgba[i..i + 4],
                    out.rgba[i..i + 4],
                    "local sharpness leaked into the uncovered half at ({x},{y})"
                );
            }
        }
        // Covered (bright) side of the step overshoots, the same signature
        // `sharpening_overshoots_at_edges_and_leaves_flat_areas_alone` checks
        // for the global pass.
        let px = |img: &RenderedImage, x: usize, y: usize| img.rgba[(y * img.width + x) * 4];
        assert!(
            px(&out, 13, 8) > px(&base, 13, 8),
            "covered side of the edge should overshoot"
        );
    }

    #[test]
    fn local_noise_only_affects_the_covered_half_and_denoises() {
        // Chroma speckle straight on the mosaic (same construction as
        // `built_in_chroma_nr_flattens_speckle_but_strength_zero_keeps_it`),
        // covering the whole frame so both halves start out equally noisy.
        // Global Color NR off so only the mask's own Local Noise amount can
        // be responsible for any flattening.
        let n = 64usize;
        let mut state = 99u32;
        let mut noise = vec![0i32; n * n];
        for v in noise.iter_mut() {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = ((state >> 8) % 200) as i32 - 100;
        }
        let raw = synth_raw(n, n, 1000, [1.0; 4], None, |x, y| {
            let nz = noise[y * n + x];
            let v = match (x % 2, y % 2) {
                (0, 0) => 500 + nz,
                (1, 1) => 500 - nz,
                _ => 500,
            };
            v.clamp(0, 1000) as u16
        });
        let mut settings = linear_settings();
        settings.color_nr = 0.0;
        // Global capture-sharpen is on by default (`Sharpen::default`) and is
        // a spatial pass that reads a few neighboring pixels — left on, its
        // Gaussian blur would smear the covered half's denoising a pixel or
        // two across the mask boundary and break the containment check below
        // for reasons that have nothing to do with Local Noise. Off isolates
        // the one effect this test is about.
        settings.sharpen = Sharpen {
            amount: 0.0,
            ..Default::default()
        };
        let base = render(&raw, &settings, &RenderParams::full()).image;

        let mut masked = settings.clone();
        masked.masks = vec![right_half_mask(LocalAdjustments {
            noise: 100.0,
            ..Default::default()
        })];
        let out = render(&raw, &masked, &RenderParams::full()).image;

        // Uncovered (left) half is byte-identical to the no-mask render.
        for y in 0..out.height {
            for x in 0..n / 2 {
                let i = (y * out.width + x) * 4;
                assert_eq!(
                    base.rgba[i..i + 4],
                    out.rgba[i..i + 4],
                    "local noise leaked into the uncovered half at ({x},{y})"
                );
            }
        }

        // Covered (right) half: mean |R - B| speckle spread must drop sharply
        // relative to the same half of the unmasked render.
        let rb_spread = |img: &RenderedImage, xs: std::ops::Range<usize>| -> f32 {
            let mut sum = 0.0f32;
            let mut count = 0usize;
            for y in 0..img.height {
                for x in xs.clone() {
                    let i = (y * img.width + x) * 4;
                    sum += (img.rgba[i] as f32 - img.rgba[i + 2] as f32).abs();
                    count += 1;
                }
            }
            sum / count as f32
        };
        let base_spread = rb_spread(&base, n / 2..n);
        let out_spread = rb_spread(&out, n / 2..n);
        assert!(
            out_spread < base_spread / 3.0,
            "local noise should flatten speckle in the covered half: {out_spread:.2} vs {base_spread:.2}"
        );
    }

    #[test]
    fn local_wb_gains_preserve_neutral_luma_and_direction() {
        let luma = |g: [f32; 3]| 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];

        // At rest the mapping is exactly the identity, so a mask that never
        // touches Temp/Tint cannot perturb a single pixel.
        let rest = local_wb_gains(0.0, 0.0);
        for gain in rest {
            assert!((gain - 1.0).abs() < 1e-6, "at-rest gains {rest:?}");
        }

        for (temp, tint) in [(100.0, 0.0), (-100.0, 0.0), (0.0, 100.0), (55.0, -30.0)] {
            let g = local_wb_gains(temp, tint);
            assert!(
                (luma(g) - 1.0).abs() < 1e-5,
                "temp {temp}, tint {tint}: gains {g:?} shift luma to {}",
                luma(g)
            );
            assert!(g.iter().all(|&v| v >= 0.0), "negative gain in {g:?}");
        }

        // Direction: +temp warms (red over blue), −temp cools, +tint pushes
        // magenta by pulling green down.
        assert!(local_wb_gains(80.0, 0.0)[0] > local_wb_gains(80.0, 0.0)[2]);
        assert!(local_wb_gains(-80.0, 0.0)[0] < local_wb_gains(-80.0, 0.0)[2]);
        assert!(local_wb_gains(0.0, 80.0)[1] < 1.0);
        assert!(local_wb_gains(0.0, -80.0)[1] > 1.0);
    }

    #[test]
    fn full_coverage_exposure_mask_approximates_the_global_slider() {
        // Local exposure applies its gain display-referred (folded into the
        // mask LUT); the linear gain commutes with the color matrix but not
        // with the highlight clip or the LUT grid, so on unclipped content
        // it matches the global slider within one 8-bit step. Sharpening off:
        // its unsharp mask would amplify that sub-step difference.
        let raw = synth_raw(16, 16, 4000, [1.0; 4], None, |x, y| {
            (200 + x * 9 + y * 11) as u16
        });
        let mut global = linear_settings();
        global.exposure = 1.0;
        global.sharpen.amount = 0.0;
        let mut masked = linear_settings();
        masked.sharpen.amount = 0.0;
        masked.masks = vec![full_mask(LocalAdjustments {
            exposure: 1.0,
            ..Default::default()
        })];
        let a = render(&raw, &global, &RenderParams::full());
        let b = render(&raw, &masked, &RenderParams::full());
        let worst = a
            .image
            .rgba
            .iter()
            .zip(&b.image.rgba)
            .map(|(&x, &y)| (x as i16 - y as i16).unsigned_abs())
            .max()
            .unwrap();
        assert!(worst <= 1, "exposure mask off by {worst} 8-bit steps");
    }

    #[test]
    fn identity_and_unpainted_masks_change_nothing() {
        // Masks that cannot affect a pixel — identity adjustments, no
        // strokes, or zero opacity — must leave the render byte-identical
        // (and cost nothing: LocalPass::build rejects them before
        // rasterizing).
        let raw = synth_raw(12, 12, 1000, [1.0; 4], None, |x, y| {
            (150 + x * 17 + y * 29) as u16
        });
        let base = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        let strong = LocalAdjustments {
            exposure: 2.0,
            ..Default::default()
        };
        let with = DevelopSettings {
            masks: vec![
                full_mask(LocalAdjustments::default()),
                Mask {
                    components: vec![MaskComponent::new(MaskGeometry::Brush { strokes: vec![] })],
                    adjustments: strong,
                    invert: false,
                    opacity: 1.0,
                },
                Mask {
                    opacity: 0.0,
                    ..full_mask(strong)
                },
            ],
            ..Default::default()
        };
        let out = render(&raw, &with, &RenderParams::full());
        assert_eq!(base.image.rgba, out.image.rgba);
    }

    #[test]
    fn mask_application_order_changes_overlapping_output() {
        // Two full-coverage masks with opposite strong exposure. A pixel crushed
        // to black can't be brightened back and a pixel blown to white can't be
        // fully recovered, so applying -EV then +EV differs from +EV then -EV.
        // Swapping the two masks therefore changes the render — locking the
        // render tail's sequential, Vec-order mask application (#242).
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |x, y| {
            (200 + x * 20 + y * 20) as u16
        });
        let bright = full_mask(LocalAdjustments {
            exposure: 5.0,
            ..Default::default()
        });
        let dark = full_mask(LocalAdjustments {
            exposure: -5.0,
            ..Default::default()
        });
        let ab = DevelopSettings {
            masks: vec![bright.clone(), dark.clone()],
            ..Default::default()
        };
        let ba = DevelopSettings {
            masks: vec![dark, bright],
            ..Default::default()
        };
        let out_ab = render(&raw, &ab, &RenderParams::full());
        let out_ba = render(&raw, &ba, &RenderParams::full());
        assert_ne!(
            out_ab.image.rgba, out_ba.image.rgba,
            "swapping the order of two overlapping masks must change the render"
        );
    }

    #[test]
    fn range_refinement_gates_the_local_effect_by_luminance() {
        // Left half dark, right half bright.
        let raw = synth_raw(
            8,
            8,
            1000,
            [1.0; 4],
            None,
            |x, _| if x < 4 { 50 } else { 950 },
        );
        let mut masked = full_mask(LocalAdjustments {
            exposure: 2.0,
            ..Default::default()
        });
        // Restrict the +2 EV to the bright half via a hard luminance band.
        masked.components[0].range = Some(RangeMask {
            channel: RangeChannel::Luminance,
            low: 0.5,
            high: 1.0,
            feather: 0.0,
        });
        let mut with = linear_settings();
        with.masks = vec![masked];
        let plain = linear_settings();

        let a = render(&raw, &plain, &RenderParams::full());
        let b = render(&raw, &with, &RenderParams::full());
        let at = |img: &[u8], x: usize, y: usize| img[(y * 8 + x) * 4] as i16;
        // Bright half (x=6) gets the masked exposure; dark half (x=1) is gated out.
        assert!(
            at(&b.image.rgba, 6, 4) > at(&a.image.rgba, 6, 4),
            "bright pixel receives +2 EV"
        );
        assert_eq!(
            at(&b.image.rgba, 1, 4),
            at(&a.image.rgba, 1, 4),
            "dark pixel excluded by the range"
        );
    }

    #[test]
    fn opacity_scales_the_local_effect() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 200);
        let px = |opacity: Option<f32>| -> u8 {
            let mut s = linear_settings();
            if let Some(op) = opacity {
                let mut m = full_mask(LocalAdjustments {
                    exposure: 1.0,
                    ..Default::default()
                });
                m.opacity = op;
                s.masks = vec![m];
            }
            let out = render(&raw, &s, &RenderParams::full());
            out.image.rgba[(4 * 8 + 4) * 4]
        };
        let (none, half, full) = (px(None), px(Some(0.5)), px(Some(1.0)));
        assert!(
            none < half && half < full,
            "half-opacity +1EV must land strictly between: {none} < {half} < {full}"
        );
    }

    #[test]
    fn masks_anchor_to_the_oriented_frame() {
        // An 8x4 sensor shot at Rotate90 displays as 4x8. A small +2EV dot
        // painted at the *final* frame's top-center must brighten there —
        // i.e. the stroke is anchored to the image the user sees, not to
        // sensor coordinates. (Sharpening off so the comparison is purely
        // local.)
        let mut raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 200);
        raw.metadata.orientation = Orientation::Rotate90;
        let mut plain = linear_settings();
        plain.sharpen.amount = 0.0;
        let mut masked = plain.clone();
        masked.masks = vec![Mask {
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![StrokePoint {
                        pos: [0.5, 0.125],
                        pressure: 1.0,
                    }],
                    size: 0.15,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: false,
                }],
            })],
            adjustments: LocalAdjustments {
                exposure: 2.0,
                ..Default::default()
            },
            invert: false,
            opacity: 1.0,
        }];
        let a = render(&raw, &plain, &RenderParams::full());
        let b = render(&raw, &masked, &RenderParams::full());
        assert_eq!((b.image.width, b.image.height), (4, 8));
        let diff = |x: usize, y: usize| -> i16 {
            let i = (y * 4 + x) * 4;
            b.image.rgba[i] as i16 - a.image.rgba[i] as i16
        };
        assert!(diff(2, 1) > 0, "dot must brighten the final frame's top");
        assert_eq!(diff(2, 6), 0, "bottom of the frame untouched");
        assert_eq!(diff(0, 7), 0, "far corner untouched");
    }

    #[test]
    fn masked_adjustment_stays_on_the_content_when_the_crop_changes() {
        // AC1 (#270): a mask anchored to the frame it was authored under must
        // keep brightening the same image content after the settings' crop
        // changes to a tighter, aspect-changed window. 64x64 uniform raw; the
        // stroke is anchored to the identity crop at working pixel (32, 16).
        let raw = synth_raw(64, 64, 1000, [1.0; 4], None, |_, _| 200);
        let anchor = Crop::default();
        let mask = Mask {
            components: vec![MaskComponent::anchored(
                MaskGeometry::Brush {
                    strokes: vec![BrushStroke {
                        points: vec![StrokePoint {
                            pos: [0.5, 0.25],
                            pressure: 1.0,
                        }],
                        size: 0.15,
                        feather: 0.0,
                        flow: 1.0,
                        density: 1.0,
                        erase: false,
                        auto_mask: false,
                    }],
                },
                CombineOp::Add,
                anchor,
            )],
            adjustments: LocalAdjustments {
                exposure: 2.0,
                ..Default::default()
            },
            invert: false,
            opacity: 1.0,
        };

        let mut plain = linear_settings();
        plain.sharpen.amount = 0.0;
        let mut masked = plain.clone();
        masked.masks = vec![mask];

        // At the anchor's own crop (no crop applied), the dot lands exactly
        // at the working pixel it was painted on.
        let a = render(&raw, &plain, &RenderParams::full());
        let b = render(&raw, &masked, &RenderParams::full());
        assert_eq!((b.image.width, b.image.height), (64, 64));
        let diff_a = |x: usize, y: usize| -> i16 {
            let i = (y * 64 + x) * 4;
            b.image.rgba[i] as i16 - a.image.rgba[i] as i16
        };
        assert!(diff_a(32, 16) > 0, "dot must brighten its painted content");
        assert_eq!(diff_a(0, 0), 0, "far corner untouched at the anchor crop");

        // A tighter, aspect-changed crop: an exact-pixel 32x24 window at
        // source offset (16, 0), aspect 4:3 vs. the anchor's 1:1. The same
        // content pixel (32,16) is now crop-local pixel (16,16). Before this
        // fix, a crop change re-interpreted the stroke's stored numbers
        // against the new crop's frame instead of anchoring them, so the
        // brightened spot would slide to a different pixel (here, (16,8) —
        // see the fail-check performed by hand before this test was kept).
        let tight = Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 0.375,
            angle: 0.0,
        };
        plain.crop = Some(tight);
        masked.crop = Some(tight);
        let a2 = render(&raw, &plain, &RenderParams::full());
        let b2 = render(&raw, &masked, &RenderParams::full());
        assert_eq!((b2.image.width, b2.image.height), (32, 24));
        let diff_b = |x: usize, y: usize| -> i16 {
            let i = (y * 32 + x) * 4;
            b2.image.rgba[i] as i16 - a2.image.rgba[i] as i16
        };
        assert!(
            diff_b(16, 16) > 0,
            "the same content must still be brightened after the crop changes"
        );
        assert_eq!(diff_b(0, 0), 0, "far corner untouched under the new crop");
        assert_eq!(
            diff_b(31, 23),
            0,
            "opposite far corner untouched under the new crop"
        );
    }

    #[test]
    fn masked_region_render_matches_the_same_rect_of_a_full_render() {
        // The region == full-rect invariant survives a feathered,
        // partial-coverage mask: coverage is a pure function of whole-frame
        // position, so the region sees the identical values.
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (100 + x * 37 + y * 53) as u16
        });
        let s = DevelopSettings {
            masks: vec![Mask {
                components: vec![MaskComponent::new(MaskGeometry::Brush {
                    strokes: vec![BrushStroke {
                        points: vec![StrokePoint {
                            pos: [0.4, 0.5],
                            pressure: 1.0,
                        }],
                        size: 0.25,
                        feather: 1.0,
                        flow: 1.0,
                        density: 1.0,
                        erase: false,
                        auto_mask: false,
                    }],
                })],
                adjustments: LocalAdjustments {
                    exposure: 1.5,
                    saturation: 30.0,
                    ..Default::default()
                },
                invert: false,
                opacity: 0.8,
            }],
            ..Default::default()
        };
        let full = render(&raw, &s, &RenderParams::full());
        let (rx, ry, rw, rh) = (5, 3, 7, 9);
        let region = render(&raw, &s, &RenderParams::for_region(rx, ry, rw, rh));
        assert_eq!((region.image.width, region.image.height), (rw, rh));
        for y in 0..rh {
            for x in 0..rw {
                let f = ((ry + y) * full.image.width + rx + x) * 4;
                let r = (y * rw + x) * 4;
                assert_eq!(
                    full.image.rgba[f..f + 4],
                    region.image.rgba[r..r + 4],
                    "pixel ({x},{y}) differs from the full render"
                );
            }
        }
    }

    #[test]
    fn auto_mask_brush_gates_on_the_pre_local_image() {
        // A 16x16 sensor with a hard dark/bright split at x=8 (values vary
        // only by x, so demosaic reproduces the step as neutral gray on both
        // sides). Both halves stay well under the white level so a +2EV local
        // exposure never clips either one to pure white — a clipped pixel
        // can't show whether it was gated or not. An auto-mask stroke
        // centered on the dark half, sized to overrun the split, must
        // brighten the dark side and leave the bright side exactly untouched
        // — the gate rejects it at rasterize time.
        let raw = synth_raw(
            16,
            16,
            1000,
            [1.0; 4],
            None,
            |x, _| if x < 8 { 20 } else { 240 },
        );
        let mut plain = linear_settings();
        plain.sharpen.amount = 0.0;

        let auto_stroke = BrushStroke {
            points: vec![StrokePoint {
                pos: [0.25, 0.5],
                pressure: 1.0,
            }],
            size: 0.75,
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: true,
        };
        let build = |stroke: BrushStroke| {
            let mut s = plain.clone();
            s.masks = vec![Mask {
                components: vec![MaskComponent::new(MaskGeometry::Brush {
                    strokes: vec![stroke],
                })],
                adjustments: LocalAdjustments {
                    exposure: 2.0,
                    ..Default::default()
                },
                invert: false,
                opacity: 1.0,
            }];
            s
        };

        let plain_out = render(&raw, &plain, &RenderParams::full()).image;
        let masked_out = render(&raw, &build(auto_stroke.clone()), &RenderParams::full()).image;

        let px = |img: &RenderedImage, x: usize, y: usize| -> [u8; 4] {
            let i = (y * img.width + x) * 4;
            [
                img.rgba[i],
                img.rgba[i + 1],
                img.rgba[i + 2],
                img.rgba[i + 3],
            ]
        };

        assert!(
            px(&masked_out, 2, 8)[0] > px(&plain_out, 2, 8)[0],
            "dark side must brighten under the auto-masked stroke"
        );
        assert_eq!(
            px(&masked_out, 13, 8),
            px(&plain_out, 13, 8),
            "bright side must be exactly unchanged: the auto-mask gate rejected it"
        );

        // The same geometric stroke with auto_mask off *does* bleed onto the
        // bright side, so the assertion above isn't vacuously true.
        let mut off_stroke = auto_stroke;
        off_stroke.auto_mask = false;
        let unguarded_out = render(&raw, &build(off_stroke), &RenderParams::full()).image;
        assert_ne!(
            px(&unguarded_out, 13, 8),
            px(&plain_out, 13, 8),
            "without auto mask the same stroke must bleed onto the bright side"
        );
    }

    #[test]
    fn rendered_mask_coverage_is_pixel_aware_and_applies_opacity_once() {
        let raw = synth_raw(
            16,
            16,
            1000,
            [1.0; 4],
            None,
            |x, _| if x < 8 { 20 } else { 240 },
        );
        let mask = Mask {
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![
                        StrokePoint {
                            pos: [0.15, 0.5],
                            pressure: 1.0,
                        },
                        StrokePoint {
                            pos: [0.85, 0.5],
                            pressure: 1.0,
                        },
                    ],
                    size: 0.2,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: true,
                }],
            })],
            adjustments: LocalAdjustments::default(),
            invert: false,
            opacity: 0.5,
        };
        let settings = DevelopSettings {
            masks: vec![mask.clone()],
            ..linear_settings()
        };
        let renderer = CpuRenderer::default();
        let working = renderer
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let rendered = renderer
            .render_mask_coverage(&working, &raw, &settings, &mask, None)
            .unwrap();

        let at = |x: usize, y: usize| rendered.coverage[y * rendered.width + x];
        assert_eq!((rendered.width, rendered.height), (16, 16));
        assert!(
            (at(3, 8) - 0.5).abs() < 1e-6,
            "full geometric coverage must carry mask opacity exactly once"
        );
        assert_eq!(
            at(13, 8),
            0.0,
            "the render-derived overlay must reject the opposite side of the edge"
        );
    }

    #[test]
    fn rendered_mask_coverage_aligns_with_final_orientation() {
        let mut raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 200);
        raw.metadata.orientation = Orientation::Rotate90;
        let mask = Mask {
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![StrokePoint {
                        pos: [0.5, 0.125],
                        pressure: 1.0,
                    }],
                    size: 0.15,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: false,
                }],
            })],
            adjustments: LocalAdjustments::default(),
            invert: false,
            opacity: 1.0,
        };
        let settings = DevelopSettings {
            masks: vec![mask.clone()],
            ..linear_settings()
        };
        let renderer = CpuRenderer::default();
        let working = renderer
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let rendered = renderer
            .render_mask_coverage(&working, &raw, &settings, &mask, None)
            .unwrap();

        assert_eq!((rendered.width, rendered.height), (4, 8));
        assert!(rendered.coverage[rendered.width + 2] > 0.0);
        assert_eq!(rendered.coverage[6 * rendered.width + 2], 0.0);
    }

    #[test]
    fn rendered_mask_coverage_reserves_none_for_cancellation() {
        let raw = synth_raw(4, 4, 1000, [1.0; 4], None, |_, _| 200);
        let mask = full_mask(LocalAdjustments::default());
        let settings = DevelopSettings {
            masks: vec![mask.clone()],
            ..Default::default()
        };
        let renderer = CpuRenderer::default();
        let working = renderer
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let cancel = AtomicBool::new(true);
        assert!(renderer
            .render_mask_coverage(&working, &raw, &settings, &mask, Some(&cancel))
            .is_none());
    }

    #[test]
    fn existing_brush_masks_render_identically_after_auto_mask() {
        // AC3: a plain brush mask (no auto_mask, no range) must still
        // reproduce the equivalent global tone/color sliders bit-for-bit —
        // the same #83 equivalence discipline as
        // `full_coverage_mask_reproduces_the_global_tone_and_color_sliders`,
        // now exercised through the auto-mask-aware code paths. Paired with
        // `masks_without_range_or_auto_mask_need_no_pixels` (develop.rs),
        // which proves `needs_pixels() == false` for this exact mask shape,
        // so "the old path is literally untouched" is mechanical, not visual.
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            (90 + x * 19 + y * 27) as u16
        });
        let adj = LocalAdjustments {
            contrast: 18.0,
            highlights: -12.0,
            shadows: 20.0,
            whites: 8.0,
            blacks: -10.0,
            saturation: 15.0,
            vibrance: -8.0,
            ..Default::default()
        };
        let mask = full_mask(adj);
        assert!(!mask.needs_pixels(), "plain brush mask needs no pixels");

        let mut global = linear_settings();
        global.contrast = adj.contrast;
        global.highlights = adj.highlights;
        global.shadows = adj.shadows;
        global.whites = adj.whites;
        global.blacks = adj.blacks;
        global.saturation = adj.saturation;
        global.vibrance = adj.vibrance;
        let mut masked = linear_settings();
        masked.masks = vec![mask];

        let a = render(&raw, &global, &RenderParams::full());
        let b = render(&raw, &masked, &RenderParams::full());
        assert_eq!(a.image.rgba, b.image.rgba);
    }

    /// Settings that bypass the base look: the fitted Camera profile is
    /// deliberately not hue-neutral (WB trim + look matrix), so pipeline
    /// -neutrality tests (demosaic/CFA correctness) render Linear.
    fn linear_settings() -> DevelopSettings {
        DevelopSettings {
            profile: Profile::Linear,
            ..Default::default()
        }
    }

    #[test]
    fn uniform_mosaic_renders_neutral_gray() {
        // Identity color matrix + neutral WB: a flat mosaic must come out with
        // R == G == B at every pixel (the normalize/invert chain is hue-neutral).
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
        let out = render(&raw, &linear_settings(), &RenderParams::full());
        for px in out.image.rgba.chunks_exact(4) {
            assert!(
                px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
                "expected gray, got {px:?}"
            );
        }
    }

    /// Canonical Fuji X-Trans 6×6 mosaic (row-major), same string the metadata
    /// tests use; here it drives the generalized render path.
    const XTRANS: &str = "GGRGGBGGBGGRRBGRBGGGBGGRGGRGGBBRGBRG";

    #[test]
    fn xtrans_uniform_mosaic_renders_neutral_gray() {
        // 6×6 X-Trans, flat field, identity matrix + neutral WB. The generalized
        // 36-cell CFA table and the pattern-sized full-res demosaic must still
        // resolve R == G == B everywhere — every output pixel has to see all
        // three colors (a regression here would leave a channel at 0 = colored).
        let mut raw = synth_raw(12, 12, 1000, [1.0; 4], None, |_, _| 300);
        raw.metadata.cfa_pattern = XTRANS.into();
        let out = render(&raw, &linear_settings(), &RenderParams::full());
        assert_eq!((out.image.width, out.image.height), (12, 12));
        for px in out.image.rgba.chunks_exact(4) {
            assert!(
                px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
                "expected gray on X-Trans flat field, got {px:?}"
            );
        }
    }

    #[test]
    fn xtrans_downsampled_renders_without_color_cast() {
        // The downsampled (block) path bumps its window to a full pattern period
        // for non-Bayer CFAs; a flat X-Trans field must stay neutral there too.
        let mut raw = synth_raw(24, 24, 1000, [1.0; 4], None, |_, _| 300);
        raw.metadata.cfa_pattern = XTRANS.into();
        let out = render(
            &raw,
            &linear_settings(),
            &RenderParams::for_max_dim(&raw, 8),
        );
        for px in out.image.rgba.chunks_exact(4) {
            assert!(
                px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
                "expected gray on downsampled X-Trans, got {px:?}"
            );
        }
    }

    #[test]
    fn built_in_chroma_nr_flattens_speckle_but_strength_zero_keeps_it() {
        // Chroma speckle straight on the mosaic: R sites lifted, B sites cut
        // by a deterministic per-pixel noise, G sites clean — demosaiced,
        // that's color noise with flat luma. The default (NR on) render must
        // come out far more neutral than a strength-0 render of the same
        // mosaic. Linear profile so base-look chroma trims don't interfere.
        let mut state = 99u32;
        let mut noise = vec![0i32; 64 * 64];
        for n in noise.iter_mut() {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *n = ((state >> 8) % 200) as i32 - 100;
        }
        let raw = synth_raw(64, 64, 1000, [1.0; 4], None, |x, y| {
            let n = noise[y * 64 + x];
            let v = match (x % 2, y % 2) {
                (0, 0) => 500 + n, // R site (RGGB)
                (1, 1) => 500 - n, // B site
                _ => 500,          // G sites
            };
            v.clamp(0, 1000) as u16
        });
        let mean_rb_spread = |strength: f32| -> f32 {
            let renderer = CpuRenderer {
                calibration: Calibration {
                    chroma_nr_strength: strength,
                    ..Default::default()
                },
                ..Default::default()
            };
            let out = renderer
                .render(&raw, &linear_settings(), &RenderParams::full())
                .unwrap();
            let sum: f32 = out
                .image
                .rgba
                .chunks_exact(4)
                .map(|px| (px[0] as f32 - px[2] as f32).abs())
                .sum();
            sum / (out.image.width * out.image.height) as f32
        };
        let (denoised, raw_spread) = (mean_rb_spread(1.0), mean_rb_spread(0.0));
        assert!(
            denoised < raw_spread / 3.0,
            "chroma NR should flatten speckle: {denoised:.2} vs {raw_spread:.2} without"
        );
    }

    #[test]
    fn mhc_is_exact_on_flat_fields_for_all_bayer_orders() {
        // Every MHC correction term is a Laplacian (zero on constants), so a
        // flat field must come back exactly flat — for any Bayer order, since
        // the kernels are chosen by mosaic geometry, not an assumed RGGB.
        for pattern in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            let mut raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
            raw.metadata.cfa_pattern = pattern.into();
            let frame = Frame::new(&raw);
            for y in 2..6 {
                for x in 2..6 {
                    for ch in frame.demosaic_mhc(x, y) {
                        assert!(
                            (ch - 0.3).abs() < 1e-5,
                            "{pattern} at ({x},{y}) not flat: {ch}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn non_bayer_2x2_patterns_keep_the_bilinear_path() {
        // A 2×2 whose Gs aren't on a diagonal isn't a Bayer mosaic; the MHC
        // kernels' geometry assumptions wouldn't hold, so Frame classifies
        // once at construction and full-res dispatch stays plain bilinear.
        let mut raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
        raw.metadata.cfa_pattern = "RGRG".into();
        assert!(!Frame::new(&raw).bayer);
        for pattern in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            let mut raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
            raw.metadata.cfa_pattern = pattern.into();
            assert!(Frame::new(&raw).bayer, "{pattern} must classify as Bayer");
        }
    }

    #[test]
    fn mhc_reproduces_a_linear_ramp_exactly() {
        // The kernels are symmetric with unit gain, so any affine field is
        // reproduced exactly — the no-op sanity between flat and edge cases.
        let raw = synth_raw(12, 12, 1000, [1.0; 4], None, |x, y| {
            (100 + 20 * x + 10 * y) as u16
        });
        let frame = Frame::new(&raw);
        for y in 2..10 {
            for x in 2..10 {
                let want = (100 + 20 * x + 10 * y) as f32 / 1000.0;
                for ch in frame.demosaic_mhc(x, y) {
                    assert!(
                        (ch - want).abs() < 1e-4,
                        "ramp at ({x},{y}): got {ch}, want {want}"
                    );
                }
            }
        }
    }

    #[test]
    fn mhc_leaves_less_false_color_than_bilinear_on_a_step_edge() {
        // A neutral diagonal step edge — the classic zipper case: the scene
        // has no color, so any R/G/B spread in the reconstruction is false
        // color, the artifact class MHC exists to reduce (#89's feather moiré
        // at macro scale). (On a purely axis-aligned step the two methods'
        // aggregate spread happens to coincide; the diagonal separates them.)
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
            if x + y < 16 {
                200
            } else {
                800
            }
        });
        let frame = Frame::new(&raw);
        let spread = |rgb: [f32; 3]| {
            rgb.iter().fold(f32::MIN, |a, &b| a.max(b))
                - rgb.iter().fold(f32::MAX, |a, &b| a.min(b))
        };
        let (mut mhc, mut bil) = (0.0f32, 0.0f32);
        for y in 2..14 {
            for x in 2..14 {
                mhc += spread(frame.demosaic_mhc(x, y));
                bil += spread(frame.demosaic_bilinear(x, y));
            }
        }
        assert!(
            mhc < bil,
            "MHC should cut edge false color: mhc {mhc:.4} vs bilinear {bil:.4}"
        );
    }

    #[test]
    fn exposure_brightens() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 200);
        let dark = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        let bright = render(
            &raw,
            &DevelopSettings {
                exposure: 1.0,
                ..Default::default()
            },
            &RenderParams::full(),
        );
        let mean = |o: &RenderOutput| {
            o.image
                .rgba
                .iter()
                .step_by(4)
                .map(|&v| v as u64)
                .sum::<u64>()
        };
        assert!(mean(&bright) > mean(&dark), "+1EV should brighten");
    }

    #[test]
    fn white_balance_shifts_channels() {
        // Boosting the red multiplier must raise red relative to blue.
        let raw = synth_raw(8, 8, 1000, [2.0, 1.0, 1.0, 1.0], None, |_, _| 300);
        let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        let px = &out.image.rgba[0..4];
        assert!(px[0] > px[2], "red-weighted WB should make R>B, got {px:?}");
    }

    #[test]
    fn custom_wb_warms_and_cools() {
        // Custom WB neutralizes the chosen illuminant: a higher Kelvin (bluer
        // illuminant) is corrected with more red / less blue than a lower one.
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
        let warm = render(
            &raw,
            &DevelopSettings {
                white_balance: WhiteBalance::Custom {
                    temperature: 9000.0,
                    tint: 0.0,
                },
                ..Default::default()
            },
            &RenderParams::full(),
        );
        let cool = render(
            &raw,
            &DevelopSettings {
                white_balance: WhiteBalance::Custom {
                    temperature: 3000.0,
                    tint: 0.0,
                },
                ..Default::default()
            },
            &RenderParams::full(),
        );
        assert!(
            warm.image.rgba[0] >= cool.image.rgba[0] && warm.image.rgba[2] <= cool.image.rgba[2],
            "warmer temp should not be bluer: warm={:?} cool={:?}",
            &warm.image.rgba[0..4],
            &cool.image.rgba[0..4]
        );
    }

    #[test]
    fn as_shot_equals_custom_at_calibrated_label() {
        // #38: a Custom WB seeded with the calibrated as-shot *label* must
        // produce the same neutralizing multipliers as As-shot — i.e.
        // `Calibration::as_shot_wb_label` is the exact inverse of the Custom
        // anchoring in `effective_wb`. This is what lets the develop UI show
        // the as-shot temp/tint and seed Custom on switch without any visible
        // change (the acceptance criterion "As-shot ↔ Custom is identical").
        let raw = synth_raw(4, 4, 4095, [2.0, 1.0, 1.5, 1.0], None, |_, _| 1000);
        let calib = Calibration::default();
        let (t0, tint0) = raw.as_shot_temp_tint();
        let (label_temp, label_tint) = calib.as_shot_wb_label(t0, tint0);

        let as_shot = DevelopSettings {
            white_balance: WhiteBalance::AsShot,
            ..Default::default()
        };
        let custom = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: label_temp,
                tint: label_tint,
            },
            ..Default::default()
        };

        let wb_as_shot = effective_wb(&raw, &as_shot, &calib);
        let wb_custom = effective_wb(&raw, &custom, &calib);
        for i in 0..3 {
            assert!(
                (wb_as_shot[i] - wb_custom[i]).abs() < 1e-3,
                "channel {i}: as-shot {} vs custom(label) {} should match",
                wb_as_shot[i],
                wb_custom[i]
            );
        }
    }

    #[test]
    fn downsample_halves_resolution() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
        let out = render(
            &raw,
            &DevelopSettings::default(),
            &RenderParams {
                downsample: 2,
                ..Default::default()
            },
        );
        assert_eq!((out.image.width, out.image.height), (4, 4));
        assert_eq!(out.image.rgba.len(), 4 * 4 * 4);
    }

    #[test]
    fn for_max_dim_picks_downsample() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
        let p = RenderParams::for_max_dim(&raw, 4);
        assert_eq!(p.downsample, 2);
        let out = render(&raw, &DevelopSettings::default(), &p);
        assert_eq!((out.image.width, out.image.height), (4, 4));
    }

    #[test]
    fn active_area_crops_render() {
        // 8×8 sensor, valid 4×4 region offset by (2,2).
        let raw = synth_raw(8, 8, 1000, [1.0; 4], Some([2, 2, 4, 4]), |_, _| 250);
        let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        assert_eq!((out.image.width, out.image.height), (4, 4));
    }

    #[test]
    fn block_and_bilinear_agree_on_flat_field() {
        // On a perfectly flat field both demosaic paths must yield the same color.
        let raw = synth_raw(8, 8, 1000, [1.5, 1.0, 1.2, 1.0], None, |_, _| 400);
        let full = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        let half = render(
            &raw,
            &DevelopSettings::default(),
            &RenderParams {
                downsample: 2,
                ..Default::default()
            },
        );
        assert_eq!(&full.image.rgba[0..3], &half.image.rgba[0..3]);
    }

    /// Red channel of the first rendered pixel for a flat gray raw at `fill`.
    fn red_at(fill: u16, settings: &DevelopSettings) -> u8 {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, move |_, _| fill);
        render(&raw, settings, &RenderParams::full()).image.rgba[0]
    }

    // Raw fills that land clearly below / above the tone-curve pivot *after* the
    // base-profile baseline exposure, so the slider-direction tests below aren't
    // masked by clipping. Re-check if `Calibration::base_exposure_ev` changes
    // materially.
    const DARK_FILL: u16 = 80;
    const BRIGHT_FILL: u16 = 350;

    #[test]
    fn base_profile_curve_keeps_endpoints_and_pivot() {
        let calib = Calibration::default();
        let base = MonotoneSpline::new(&BASE_CURVE_XS, &calib.base_curve);
        let apply = |v: f32| base.eval(v);
        assert!(apply(0.0).abs() < 1e-6);
        assert!((apply(1.0) - 1.0).abs() < 1e-6);
        // The fitted curve isn't pinned at the pivot, but mid-gray stays close.
        assert!((apply(0.5) - 0.5).abs() < 0.05, "mid-gray ~fixed");
        // Adds contrast: darkens below the pivot, brightens above.
        assert!(apply(0.25) < 0.25 && apply(0.75) > 0.75);
    }

    #[test]
    fn default_render_applies_the_base_look() {
        // With the base profile, a default render is *not* a flat passthrough:
        // a mid-low tone is lifted by the baseline exposure well above its bare
        // gamma-encoded value.
        let bare = (color::srgb_gamma(0.30) * 255.0) as u8;
        assert!(
            red_at(300, &DevelopSettings::default()) > bare + 10,
            "baseline exposure should lift the default render"
        );
    }

    #[test]
    fn linear_profile_bypasses_the_base_look() {
        // Profile::Linear restores the bare scene-linear→sRGB render: no
        // baseline exposure, no base curve — a flat passthrough at defaults.
        let linear = DevelopSettings {
            profile: Profile::Linear,
            ..Default::default()
        };
        let bare = (color::srgb_gamma(0.30) * 255.0 + 0.5) as u8;
        assert_eq!(red_at(300, &linear), bare);
        assert!(red_at(300, &DevelopSettings::default()) > red_at(300, &linear));
    }

    #[test]
    fn contrast_steepens_and_flattens_tones() {
        let base = DevelopSettings::default();
        let more = DevelopSettings {
            contrast: 80.0,
            ..Default::default()
        };
        let less = DevelopSettings {
            contrast: -80.0,
            ..Default::default()
        };
        // A dark tone (below the 0.5 pivot) darkens with +contrast, lifts with −.
        assert!(red_at(DARK_FILL, &more) < red_at(DARK_FILL, &base));
        assert!(red_at(DARK_FILL, &less) > red_at(DARK_FILL, &base));
        // A bright tone (above the pivot) brightens with +contrast.
        assert!(red_at(BRIGHT_FILL, &more) > red_at(BRIGHT_FILL, &base));
    }

    #[test]
    fn whites_and_blacks_remap_endpoints() {
        let base = DevelopSettings::default();
        let crush = DevelopSettings {
            blacks: -100.0,
            ..Default::default()
        };
        let lift = DevelopSettings {
            whites: 100.0,
            ..Default::default()
        };
        assert!(
            red_at(DARK_FILL, &crush) < red_at(DARK_FILL, &base),
            "−blacks crushes"
        );
        assert!(
            red_at(BRIGHT_FILL, &lift) > red_at(BRIGHT_FILL, &base),
            "+whites brightens"
        );
    }

    #[test]
    fn highlights_and_shadows_target_their_regions() {
        let base = DevelopSettings::default();
        let lift_sh = DevelopSettings {
            shadows: 100.0,
            ..Default::default()
        };
        let recover_hi = DevelopSettings {
            highlights: -100.0,
            ..Default::default()
        };
        assert!(
            red_at(DARK_FILL, &lift_sh) > red_at(DARK_FILL, &base),
            "+shadows lifts darks"
        );
        assert!(
            red_at(BRIGHT_FILL, &recover_hi) < red_at(BRIGHT_FILL, &base),
            "−highlights recovers brights"
        );
    }

    #[test]
    fn saturation_grayscales_and_boosts() {
        // Red-weighted WB makes a chromatic pixel (R>G,B). Keep the fill low so
        // the base-profile baseline exposure doesn't clip channels to 255 (which
        // would mask the chroma spread).
        let raw = synth_raw(8, 8, 1000, [2.0, 1.0, 1.4, 1.0], None, |_, _| 50);
        let spread = |s: &DevelopSettings| {
            let px = render(&raw, s, &RenderParams::full()).image.rgba;
            px[0].abs_diff(px[2])
        };
        let base = spread(&DevelopSettings::default());
        let gray = spread(&DevelopSettings {
            saturation: -100.0,
            ..Default::default()
        });
        // +25, not +100: the fitted +saturation response is strong enough
        // that a full boost clips this pixel's red to 255, which *narrows*
        // the spread — the direction check needs an unclipped boost.
        let boosted = spread(&DevelopSettings {
            saturation: 25.0,
            ..Default::default()
        });
        assert_eq!(gray, 0, "−100 saturation is grayscale");
        assert!(boosted > base, "+saturation widens channel spread");
    }

    /// The whole point of #83: one cached demosaic head, developed with many
    /// different settings, must be byte-identical to rendering each setting from
    /// scratch. This is what guarantees the live-preview cache never serves a
    /// stale result and that the split is a true no-op vs. the fused pipeline.
    #[test]
    fn cached_head_matches_a_fresh_render_for_every_edit() {
        // A non-flat, chromatic mosaic so tone/color/WB edits actually differ.
        let raw = synth_raw(24, 16, 1000, [1.6, 1.0, 1.3, 1.0], None, |x, y| {
            120 + ((x * 7 + y * 13) % 400) as u16
        });
        let r = CpuRenderer::default();
        let edits = [
            DevelopSettings::default(),
            DevelopSettings {
                exposure: 0.8,
                ..Default::default()
            },
            DevelopSettings {
                contrast: 45.0,
                shadows: 30.0,
                ..Default::default()
            },
            DevelopSettings {
                saturation: -60.0,
                vibrance: 40.0,
                ..Default::default()
            },
            DevelopSettings {
                white_balance: WhiteBalance::Custom {
                    temperature: 7200.0,
                    tint: 8.0,
                },
                ..Default::default()
            },
            DevelopSettings {
                orientation: Some(Orientation::Rotate90),
                ..Default::default()
            },
        ];
        for ds in [1usize, 2, 3] {
            let params = RenderParams {
                downsample: ds,
                ..Default::default()
            };
            // One head, reused for every edit — the cache path.
            let head = r.working_image(&raw, &params, None).unwrap();
            for s in &edits {
                let cached = r.render_working(&head, &raw, s, None).unwrap();
                let fresh = r.render(&raw, s, &params).unwrap().image;
                assert_eq!(
                    cached, fresh,
                    "cached-head render must equal a fresh render (ds={ds}, settings={s:?})"
                );
            }
        }
    }

    fn noisy_detail_raw() -> DecodedRaw {
        synth_raw(64, 64, 4095, [1.7, 1.0, 1.3, 1.0], None, |x, y| {
            let base = 1200 + ((x * 29 + y * 43 + x * y * 3) % 900) as i32;
            let chroma = ((x * 61 + y * 31 + x * y * 17) % 301) as i32 - 150;
            let luma = ((x * 47 + y * 73 + x * y * 13) % 81) as i32 - 40;
            let value = match (x % 2, y % 2) {
                (0, 0) => base + chroma + luma,
                (1, 1) => base - chroma + luma,
                _ => base + luma,
            };
            value.clamp(0, 4095) as u16
        })
    }

    fn nr_settings(color_nr: f32, luma_nr: f32) -> DevelopSettings {
        DevelopSettings {
            profile: Profile::Linear,
            color_nr,
            luma_nr,
            sharpen: Sharpen {
                amount: 0.0,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn one_cached_head_renders_distinct_nr_amounts_and_matches_fresh() {
        let raw = noisy_detail_raw();
        let renderer = CpuRenderer::default();
        let params = RenderParams::full();
        let head = renderer.working_image(&raw, &params, None).unwrap();
        let settings = [
            nr_settings(0.0, 0.0),
            nr_settings(25.0, 0.0),
            nr_settings(100.0, 0.0),
            nr_settings(25.0, 100.0),
        ];
        let cached: Vec<RenderedImage> = settings
            .iter()
            .map(|s| {
                let from_head = renderer.render_working(&head, &raw, s, None).unwrap();
                let fresh = renderer.render(&raw, s, &params).unwrap().image;
                assert_eq!(from_head, fresh);
                from_head
            })
            .collect();
        assert_ne!(cached[0], cached[1], "Color 0 and 25 must differ");
        assert_ne!(
            cached[1], cached[2],
            "Color above 25 must keep changing output"
        );
        assert_ne!(cached[1], cached[3], "Luminance 0 and 100 must differ");
    }

    #[test]
    fn nr_boundaries_keep_full_and_region_renders_byte_identical() {
        let raw = noisy_detail_raw();
        let (rx, ry, rw, rh) = (17, 11, 29, 31);
        for settings in [
            nr_settings(0.0, 0.0),
            nr_settings(25.0, 0.0),
            nr_settings(100.0, 0.0),
            nr_settings(25.0, 100.0),
        ] {
            let full = render(&raw, &settings, &RenderParams::full()).image;
            let region = render(&raw, &settings, &RenderParams::for_region(rx, ry, rw, rh)).image;
            assert_eq!((region.width, region.height), (rw, rh));
            for y in 0..rh {
                for x in 0..rw {
                    let fi = ((ry + y) * full.width + rx + x) * 4;
                    let ri = (y * rw + x) * 4;
                    assert_eq!(
                        full.rgba[fi..fi + 4],
                        region.rgba[ri..ri + 4],
                        "NR region collision at ({x},{y}) for {settings:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn coarse_heads_safely_skip_full_resolution_nr() {
        let raw = noisy_detail_raw();
        let params = RenderParams {
            downsample: 2,
            ..Default::default()
        };
        let off = render(&raw, &nr_settings(0.0, 0.0), &params).image;
        let strong = render(&raw, &nr_settings(100.0, 100.0), &params).image;
        assert_eq!(off, strong);
    }

    #[test]
    fn range_masks_and_final_output_share_the_denoised_camera_pixel() {
        let raw = noisy_detail_raw();
        let plain = nr_settings(25.0, 0.0);
        let strong = nr_settings(25.0, 100.0);
        let plain_image = render(&raw, &plain, &RenderParams::full()).image;
        let strong_image = render(&raw, &strong, &RenderParams::full()).image;

        let ((pixel_index, channel), delta) = (0..strong_image.width * strong_image.height)
            .flat_map(|i| (0..3).map(move |channel| (i, channel)))
            .filter(|&(i, channel)| (20..=210).contains(&strong_image.rgba[i * 4 + channel]))
            .map(|(i, channel)| {
                (
                    (i, channel),
                    strong_image.rgba[i * 4 + channel].abs_diff(plain_image.rgba[i * 4 + channel]),
                )
            })
            .max_by_key(|&(_, delta)| delta)
            .unwrap();
        assert!(
            delta >= 3,
            "fixture needs a visible luma-NR pixel collision"
        );

        let center = strong_image.rgba[pixel_index * 4 + channel] as f32 / 255.0;
        let half_width = 1.5 / 255.0;
        let mut mask = full_mask(LocalAdjustments {
            exposure: 0.5,
            ..Default::default()
        });
        mask.components[0].range = Some(RangeMask {
            channel: [RangeChannel::Red, RangeChannel::Green, RangeChannel::Blue][channel],
            low: center - half_width,
            high: center + half_width,
            feather: 0.0,
        });
        let mut ranged = strong;
        ranged.masks = vec![mask];
        let ranged_image = render(&raw, &ranged, &RenderParams::full()).image;
        assert!(
            ranged_image.rgba[pixel_index * 4 + channel]
                > strong_image.rgba[pixel_index * 4 + channel],
            "range selection derived from the denoised pixel must affect that same output pixel"
        );
    }

    #[test]
    fn render_plan_reports_effective_nr_amounts() {
        let settings = DevelopSettings {
            color_nr: f32::NAN,
            luma_nr: 140.0,
            ..Default::default()
        };
        let plan = build_plan(&settings, &Calibration::default());
        let step = plan
            .steps
            .iter()
            .find(|step| step.stage == RenderStage::NoiseReduction)
            .unwrap();
        assert_eq!(
            step.note,
            "Color 25.0, Luminance 100.0 (full-resolution only)"
        );
    }

    #[test]
    fn render_plan_reports_color_grading_status() {
        fn grading_note(plan: &RenderPlan) -> &str {
            &plan
                .steps
                .iter()
                .find(|step| step.stage == RenderStage::ColorGrading)
                .unwrap()
                .note
        }

        let mut settings = DevelopSettings::default();
        let off = build_plan(&settings, &Calibration::default());
        assert_eq!(grading_note(&off), "off");

        settings.color_grade.shadows.sat = 30.0;
        settings.color_grade.global.luma = 12.0;
        settings.color_grade.blending = 65.0;
        settings.color_grade.balance = -20.0;
        let active = build_plan(&settings, &Calibration::default());
        assert_eq!(
            grading_note(&active),
            "active (2 wheels), blending 65, balance -20"
        );
    }

    #[test]
    fn working_head_is_independent_of_settings() {
        // The head takes no settings; building it under wildly different edits
        // must yield the identical buffer (the invariant behind the cache key).
        let raw = synth_raw(16, 16, 1000, [1.4, 1.0, 1.2, 1.0], None, |x, y| {
            50 + ((x + y) * 11 % 500) as u16
        });
        let r = CpuRenderer::default();
        let params = RenderParams {
            downsample: 2,
            ..Default::default()
        };
        let a = r.working_image(&raw, &params, None).unwrap();
        let b = r.working_image(&raw, &params, None).unwrap();
        assert_eq!(a, b);
        // A finer resolution is a different head (different cache entry).
        let full = r.working_image(&raw, &RenderParams::full(), None).unwrap();
        assert_ne!((full.width, full.height), (a.width, a.height));
    }

    #[test]
    fn a_tripped_cancel_abandons_the_render() {
        let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |_, _| 300);
        let r = CpuRenderer::default();
        let params = RenderParams::full();
        let flag = AtomicBool::new(true);
        assert!(
            r.working_image(&raw, &params, Some(&flag)).is_none(),
            "head bails when cancel is already set"
        );
        // Build a real head, then a pre-tripped cancel must abort the tail too.
        let head = r.working_image(&raw, &params, None).unwrap();
        assert!(
            r.render_working(&head, &raw, &DevelopSettings::default(), Some(&flag))
                .is_none(),
            "tail bails when cancel is already set"
        );
        // A live (untripped) flag renders normally.
        let live = AtomicBool::new(false);
        assert!(r
            .render_working(&head, &raw, &DevelopSettings::default(), Some(&live))
            .is_some());

        let strong = DevelopSettings {
            color_nr: 100.0,
            luma_nr: 100.0,
            ..Default::default()
        };
        assert!(
            r.render_working(&head, &raw, &strong, Some(&flag))
                .is_none(),
            "tail cancellation must abandon extra NR filtering"
        );
    }

    use crate::develop::Sharpen;

    /// A vertical step edge (dark left half, bright right half), rendered
    /// Linear so the base look doesn't reshape tones under the assertions.
    fn step_raw() -> DecodedRaw {
        synth_raw(
            24,
            16,
            1000,
            [1.0; 4],
            None,
            |x, _| {
                if x < 12 {
                    100
                } else {
                    600
                }
            },
        )
    }

    fn sharpen_settings(sharpen: Sharpen) -> DevelopSettings {
        DevelopSettings {
            profile: Profile::Linear,
            sharpen,
            ..Default::default()
        }
    }

    /// Red channel at (x, y) of a full-res render.
    fn red_px(raw: &DecodedRaw, s: &DevelopSettings, x: usize, y: usize) -> u8 {
        let img = render(raw, s, &RenderParams::full()).image;
        img.rgba[(y * img.width + x) * 4]
    }

    #[test]
    fn region_renders_sharpen_at_their_true_resolution() {
        // The sigma comes from the head's recorded downsample, not its width:
        // a narrow full-res region must still sharpen (inferring the scale
        // from the width used to collapse the sigma and silently skip the
        // pass, so region-based metrics measured an unsharpened pipeline).
        let raw = step_raw();
        let region = RenderParams::for_region(8, 4, 8, 8); // spans the edge
        let on = render(
            &raw,
            &sharpen_settings(Sharpen {
                amount: 150.0,
                ..Default::default()
            }),
            &region,
        );
        let off = render(
            &raw,
            &sharpen_settings(Sharpen {
                amount: 0.0,
                ..Default::default()
            }),
            &region,
        );
        assert_ne!(
            on.image, off.image,
            "sharpening must apply inside a full-res region render"
        );
    }

    #[test]
    fn sharpening_overshoots_at_edges_and_leaves_flat_areas_alone() {
        let raw = step_raw();
        let off = sharpen_settings(Sharpen {
            amount: 0.0,
            ..Default::default()
        });
        let on = sharpen_settings(Sharpen {
            amount: 150.0,
            ..Default::default()
        });
        // Classic unsharp-mask signature at the edge (x = 11|12, mid row):
        // undershoot on the dark side, overshoot on the bright side.
        assert!(
            red_px(&raw, &on, 10, 8) < red_px(&raw, &off, 10, 8),
            "dark side of the edge should undershoot"
        );
        assert!(
            red_px(&raw, &on, 13, 8) > red_px(&raw, &off, 13, 8),
            "bright side of the edge should overshoot"
        );
        // Far from the edge the high-pass is zero: flat areas are untouched.
        assert_eq!(red_px(&raw, &on, 2, 8), red_px(&raw, &off, 2, 8));
        assert_eq!(red_px(&raw, &on, 21, 8), red_px(&raw, &off, 21, 8));
    }

    #[test]
    fn masking_suppresses_sharpening_below_the_edge_threshold() {
        let raw = step_raw();
        let off = render(
            &raw,
            &sharpen_settings(Sharpen {
                amount: 0.0,
                ..Default::default()
            }),
            &RenderParams::full(),
        )
        .image;
        let diff_vs_off = |masking: f32| -> u8 {
            let img = render(
                &raw,
                &sharpen_settings(Sharpen {
                    amount: 150.0,
                    masking,
                    ..Default::default()
                }),
                &RenderParams::full(),
            )
            .image;
            img.rgba
                .iter()
                .zip(&off.rgba)
                .map(|(&a, &b)| a.abs_diff(b))
                .max()
                .unwrap()
        };
        let unmasked = diff_vs_off(0.0);
        let masked = diff_vs_off(100.0);
        assert!(unmasked >= 5, "unmasked sharpening must move edge pixels");
        assert!(
            masked < unmasked,
            "masking 100 must suppress this soft edge: masked {masked} vs unmasked {unmasked}"
        );
    }

    #[test]
    fn sharpen_mask_overlay_is_white_unmasked_black_when_off() {
        let raw = step_raw();
        let r = CpuRenderer::default();
        let head = r.working_image(&raw, &RenderParams::full(), None).unwrap();
        let overlay = |sharpen: Sharpen| {
            r.render_sharpen_mask(&head, &raw, &sharpen_settings(sharpen), None)
                .unwrap()
        };

        // Masking 0: everything is sharpened — an all-white overlay.
        let white = overlay(Sharpen::default());
        assert!(white.rgba.chunks_exact(4).all(|px| px[0] == 255));

        // Amount 0: the pass is off — an all-black overlay.
        let black = overlay(Sharpen {
            amount: 0.0,
            ..Default::default()
        });
        assert!(black.rgba.chunks_exact(4).all(|px| px[0] == 0));

        // Masking 100: flat areas go dark (suppressed) — e.g. the corner.
        let masked = overlay(Sharpen {
            masking: 100.0,
            ..Default::default()
        });
        assert_eq!(masked.rgba[0], 0, "flat corner is masked out");
        // The overlay is grayscale (R == G == B) and registers with the render.
        assert_eq!((masked.width, masked.height), (white.width, white.height));
        for px in masked.rgba.chunks_exact(4) {
            assert!(px[0] == px[1] && px[1] == px[2]);
        }
    }

    #[test]
    fn downsampled_previews_skip_sharpening_like_lightroom() {
        // radius 1.0 at downsample 4 → sigma 0.25 < MIN_SHARPEN_SIGMA: the
        // pass is skipped, so the render must be byte-identical to amount 0
        // (Lightroom likewise only shows sharpening near 1:1).
        let raw = step_raw();
        let p = RenderParams {
            downsample: 4,
            ..Default::default()
        };
        let on = render(
            &raw,
            &sharpen_settings(Sharpen {
                amount: 150.0,
                ..Default::default()
            }),
            &p,
        );
        let off = render(
            &raw,
            &sharpen_settings(Sharpen {
                amount: 0.0,
                ..Default::default()
            }),
            &p,
        );
        assert_eq!(on.image, off.image);
    }

    #[test]
    fn sharpen_cancel_bails_between_passes() {
        let raw = step_raw();
        let r = CpuRenderer::default();
        let head = r.working_image(&raw, &RenderParams::full(), None).unwrap();
        let tripped = AtomicBool::new(true);
        assert!(r
            .render_sharpen_mask(&head, &raw, &DevelopSettings::default(), Some(&tripped))
            .is_none());
    }

    #[test]
    fn gaussian_blur_preserves_a_flat_plane() {
        let flat = vec![0.4f32; 8 * 6];
        let out = gaussian_blur(&flat, 8, 6, 1.0, None).unwrap();
        for v in out {
            assert!((v - 0.4).abs() < 1e-5);
        }
    }

    #[test]
    fn vibrance_boosts_chroma() {
        // Dim fill + mild boost: the fitted vibrance response clips a bright
        // pixel's dominant channel at full strength, which would mask the
        // spread widening this asserts.
        let raw = synth_raw(8, 8, 1000, [1.3, 1.0, 1.1, 1.0], None, |_, _| 150);
        let spread = |s: &DevelopSettings| {
            let px = render(&raw, s, &RenderParams::full()).image.rgba;
            px[0].abs_diff(px[2])
        };
        let base = spread(&DevelopSettings::default());
        let vibrant = spread(&DevelopSettings {
            vibrance: 40.0,
            ..Default::default()
        });
        assert!(vibrant > base, "+vibrance widens channel spread");
    }
}
