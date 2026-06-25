//! Render pipeline: turns a decoded RAW mosaic + [`DevelopSettings`] into a
//! viewable sRGB image. The stages, in order:
//!
//!   1. **Levels normalize** — subtract per-channel black, scale to white level.
//!   2. **White balance** — apply as-shot (or custom) multipliers.
//!   3. **Demosaic** — interpolate full RGB from the Bayer mosaic (bilinear at
//!      full res; block-averaged when downsampling for a fast preview).
//!   4. **Color space** — camera-native RGB → linear sRGB via the color matrix.
//!   5. **Tone** — exposure (further tone/contrast tracked in #4).
//!   6. **Output** — sRGB gamma encode to 8-bit RGBA.
//!
//! [`build_plan`] still reports the ordered stages and their status so the
//! architecture stays introspectable, and a luminance [`Histogram`] is computed
//! from the source mosaic. The [`Renderer`] trait is the seam a future GPU
//! backend plugs into.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::color;
use crate::develop::{DevelopSettings, WhiteBalance};
use crate::error::Result;
use crate::raw::DecodedRaw;

/// Ordered stages of the develop pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderStage {
    Decode,
    LevelsNormalize,
    WhiteBalance,
    Demosaic,
    ColorSpaceTransform,
    ToneAndContrast,
    ColorAdjustments,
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
            ColorSpaceTransform,
            ToneAndContrast,
            ColorAdjustments,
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
}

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

/// Controls render resolution. A `downsample` of 1 renders the full active area
/// (bilinear demosaic); ≥2 block-averages the mosaic for a fast, artifact-free
/// preview at 1/n resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderParams {
    pub downsample: usize,
}

impl Default for RenderParams {
    fn default() -> Self {
        RenderParams { downsample: 1 }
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
        RenderParams { downsample }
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
}

impl Default for CpuRenderer {
    fn default() -> Self {
        CpuRenderer {
            histogram_bins: 256,
        }
    }
}

impl Renderer for CpuRenderer {
    fn render(
        &self,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        params: &RenderParams,
    ) -> Result<RenderOutput> {
        let image = render_image(raw, settings, params);
        let histogram =
            Histogram::from_samples(&raw.samples, raw.metadata.white_level, self.histogram_bins);
        Ok(RenderOutput {
            image,
            plan: build_plan(settings),
            histogram,
        })
    }
}

/// The valid sensor rectangle `(x, y, w, h)` to render: the active area if the
/// decoder reported one, else the full mosaic.
fn roi(raw: &DecodedRaw) -> (usize, usize, usize, usize) {
    match raw.metadata.active_area {
        Some([x, y, w, h]) if w > 0 && h > 0 => (x as usize, y as usize, w as usize, h as usize),
        _ => (0, 0, raw.width, raw.height),
    }
}

/// White-balance multipliers [r, g, b] to apply in linear camera space.
fn effective_wb(raw: &DecodedRaw, settings: &DevelopSettings) -> [f32; 3] {
    let c = raw.metadata.wb_coeffs;
    let base = [c[0], c[1], c[2]];
    match settings.white_balance {
        WhiteBalance::AsShot => base,
        // Provisional custom WB: a coarse warm/cool + green/magenta nudge around
        // the as-shot multipliers. A proper temperature→multiplier model is
        // tracked by the tone/WB issue (#4); the GUI doesn't drive this yet.
        WhiteBalance::Custom { temperature, tint } => {
            let t = (temperature / 5500.0).clamp(0.3, 3.0);
            [base[0] * t, base[1] * (1.0 - tint / 1000.0), base[2] / t]
        }
    }
}

/// Per-render sensor context. Hoists the values that are constant across a
/// render — the 2×2 CFA phase table, per-phase black levels, and normalization
/// reciprocals — out of the per-pixel hot loop, so the inner demosaic does only
/// table lookups, a subtract, and a multiply (no string parsing or divides).
struct Frame<'a> {
    samples: &'a [u16],
    width: usize,
    height: usize,
    /// Plane index (0=R, 1=G, 2=B) by mosaic phase `(y&1)*2 + (x&1)`.
    cfa_plane: [usize; 4],
    /// Black level by mosaic phase.
    black: [f32; 4],
    /// `1 / (white - black)` by mosaic phase.
    inv_range: [f32; 4],
}

impl<'a> Frame<'a> {
    fn new(raw: &'a DecodedRaw) -> Self {
        let white = raw.metadata.white_level.max(1) as f32;
        let bl = &raw.metadata.black_levels;
        let black: [f32; 4] = std::array::from_fn(|i| match bl.len() {
            0 => 0.0,
            n if n >= 4 => bl[i],
            _ => bl[0],
        });
        let inv_range: [f32; 4] = std::array::from_fn(|i| 1.0 / (white - black[i]).max(1.0));
        let cfa_plane: [usize; 4] =
            std::array::from_fn(|i| raw.metadata.cfa_color_at(i / 2, i % 2).plane());
        Frame {
            samples: &raw.samples,
            width: raw.width,
            height: raw.height,
            cfa_plane,
            black,
            inv_range,
        }
    }

    #[inline]
    fn phase(&self, x: usize, y: usize) -> usize {
        (y & 1) * 2 + (x & 1)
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

/// Run the full pixel pipeline, producing the developed sRGB image.
fn render_image(
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    params: &RenderParams,
) -> RenderedImage {
    let (x0, y0, rw, rh) = roi(raw);
    let ds = params.downsample.max(1);
    let out_w = (rw / ds).max(1);
    let out_h = (rh / ds).max(1);

    let frame = Frame::new(raw);
    let wb = effective_wb(raw, settings);
    let exposure_gain = 2.0f32.powf(settings.exposure);
    let cam2rgb = color::cam_to_srgb(&raw.metadata.color_matrix);

    let mut rgba = vec![0u8; out_w * out_h * 4];
    rgba.par_chunks_mut(out_w * 4)
        .enumerate()
        .for_each(|(oy, row)| {
            for ox in 0..out_w {
                // Source camera RGB (linear, normalized).
                let cam = if ds == 1 {
                    frame.demosaic_bilinear(x0 + ox, y0 + oy)
                } else {
                    frame.demosaic_block(x0 + ox * ds, y0 + oy * ds, ds)
                };
                // White balance + exposure, in linear light.
                let lin = [
                    cam[0] * wb[0] * exposure_gain,
                    cam[1] * wb[1] * exposure_gain,
                    cam[2] * wb[2] * exposure_gain,
                ];
                // Camera-native → linear sRGB, gamut-clip, gamma encode.
                let srgb = color::clip_highlights(color::mat3_apply(&cam2rgb, lin));
                let px = &mut row[ox * 4..ox * 4 + 4];
                px[0] = (color::srgb_gamma(srgb[0]) * 255.0 + 0.5) as u8;
                px[1] = (color::srgb_gamma(srgb[1]) * 255.0 + 0.5) as u8;
                px[2] = (color::srgb_gamma(srgb[2]) * 255.0 + 0.5) as u8;
                px[3] = 255;
            }
        });

    RenderedImage {
        width: out_w,
        height: out_h,
        rgba,
    }
}

/// Describe the pipeline given current settings — which stages run, which are
/// stubs, and what each would do with these adjustments.
fn build_plan(settings: &DevelopSettings) -> RenderPlan {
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
            note: "bilinear (full-res) / block-average (preview)".to_string(),
        },
        RenderStep {
            stage: ColorSpaceTransform,
            status: Implemented,
            note: "camera native -> sRGB via color matrix".to_string(),
        },
        RenderStep {
            stage: ToneAndContrast,
            status: Planned,
            note: format!(
                "exposure {:+.2}EV applied; contrast {:+.0}/hi {:+.0}/sh {:+.0}/wh {:+.0}/bl {:+.0} pending",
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
            status: Planned,
            note: format!(
                "vibrance {:+.0}, saturation {:+.0}",
                settings.vibrance, settings.saturation
            ),
        },
        RenderStep {
            stage: CropAndGeometry,
            status: Planned,
            note: match &settings.crop {
                Some(c) if !c.is_full_frame() => {
                    format!("crop {:.2}x{:.2} @ {:+.1}°", c.width, c.height, c.angle)
                }
                _ => "full frame".to_string(),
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

    #[test]
    fn plan_marks_implemented_and_planned() {
        let plan = build_plan(&DevelopSettings::default());
        let implemented = plan
            .steps
            .iter()
            .filter(|s| s.status == StageStatus::Implemented)
            .count();
        // decode, levels, WB, demosaic, color, output (tone/color/geometry pending).
        assert_eq!(implemented, 6);
        assert_eq!(plan.steps.len(), RenderStage::pipeline().len());
    }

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
            bits_per_sample: 16,
            white_level: white,
            black_levels: vec![0.0; 4],
            wb_coeffs: wb,
            color_matrix: IDENTITY_CM,
            active_area,
            gps: None,
            copyright: None,
            artist: None,
        };
        DecodedRaw {
            metadata,
            width: w,
            height: h,
            samples,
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
    fn uniform_mosaic_renders_neutral_gray() {
        // Identity color matrix + neutral WB: a flat mosaic must come out with
        // R == G == B at every pixel (the normalize/invert chain is hue-neutral).
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
        let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
        for px in out.image.rgba.chunks_exact(4) {
            assert!(
                px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
                "expected gray, got {px:?}"
            );
        }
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
        // Provisional custom WB: higher Kelvin should push warmer (more red,
        // less blue) than a lower one. Exercises the Custom branch.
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
    fn downsample_halves_resolution() {
        let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
        let out = render(
            &raw,
            &DevelopSettings::default(),
            &RenderParams { downsample: 2 },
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
            &RenderParams { downsample: 2 },
        );
        assert_eq!(&full.image.rgba[0..3], &half.image.rgba[0..3]);
    }
}
