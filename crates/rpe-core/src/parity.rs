//! Reference-render **parity metric**: how close a developed image is to an
//! external reference render (e.g. a Lightroom export of the same RAW).
//!
//! This is the measurement substrate for render-pipeline parity work. Given our
//! [`RenderedImage`] and a reference RGB image, [`compare`] reports a perceptual
//! difference in **CIELAB**, deliberately split so each pipeline stage can be
//! tuned against the part of the error it owns:
//!
//!   * `luma_rms` — RMS of ΔL\* (a **tone** error: brightness/contrast). Drives
//!     the base tone curve / camera-look work.
//!   * `chroma_rms` — RMS of Δa\*b\* (a **color** error: white balance / cast).
//!     Drives white-balance and color-rendering work.
//!   * `delta_e_*` — full ΔE76 (Euclidean Lab distance) summary stats.
//!
//! Both images are decoded to linear light, resized to a common comparison size
//! (which absorbs demosaic / resampling / minor-crop differences), then scored
//! per pixel. Resampling happens in **linear** light so the tone metric isn't
//! biased by gamma-space averaging.

use image::{imageops::FilterType, ImageBuffer, Rgb, RgbImage};

use crate::color;
use crate::render::RenderedImage;

/// Linear-light RGB working image (resampling and comparison happen here).
type LinearImage = ImageBuffer<Rgb<f32>, Vec<f32>>;

/// Tuning for [`compare`] / [`diff_image`].
#[derive(Debug, Clone, Copy)]
pub struct ParityOptions {
    /// Longer side, in pixels, of the common size both images are resized to
    /// before comparison. Downscaling makes the metric robust to demosaic and
    /// resampling differences; the images are never upscaled past their source.
    pub compare_dim: u32,
}

impl Default for ParityOptions {
    fn default() -> Self {
        ParityOptions { compare_dim: 512 }
    }
}

/// Perceptual difference between a developed image and a reference render.
/// Lower is closer; all distances are in CIELAB units (ΔE).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParityReport {
    /// Comparison size both images were resized to.
    pub compare_width: u32,
    pub compare_height: u32,
    /// Mean full ΔE76 over all compared pixels.
    pub delta_e_mean: f32,
    /// 95th-percentile ΔE76 (ignores a few worst outliers; tracks the bulk).
    pub delta_e_p95: f32,
    /// Worst single-pixel ΔE76.
    pub delta_e_max: f32,
    /// RMS of ΔL\* — the **tone** (brightness/contrast) component of the error.
    pub luma_rms: f32,
    /// RMS of Δa\*b\* — the **color** (white-balance/cast) component.
    pub chroma_rms: f32,
}

/// Compare a developed image against a reference render. See the module docs for
/// what each field of the [`ParityReport`] means and which stage it informs.
pub fn compare(
    rendered: &RenderedImage,
    reference: &RgbImage,
    opts: &ParityOptions,
) -> ParityReport {
    Reference::new(reference, opts).score(rendered)
}

/// A reference render pre-aligned for repeated scoring: decoded to linear,
/// resized to the comparison size, and converted to Lab **once**. Use this
/// (instead of [`compare`]) when scoring many renders against the same
/// reference — e.g. the calibration fitter's inner loop — where re-aligning
/// the reference would dominate the cost.
pub struct Reference {
    cw: u32,
    ch: u32,
    lab: Vec<[f32; 3]>,
}

impl Reference {
    pub fn new(reference: &RgbImage, opts: &ParityOptions) -> Reference {
        let (cw, ch) = compare_size(reference.width(), reference.height(), opts.compare_dim);
        let lin = resize_linear(&reference_to_linear(reference), cw, ch);
        Reference {
            cw,
            ch,
            lab: to_lab(&lin),
        }
    }

    /// Comparison size `(width, height)` this reference was aligned to.
    pub fn compare_size(&self) -> (u32, u32) {
        (self.cw, self.ch)
    }

    /// Score one rendered image against this reference.
    pub fn score(&self, rendered: &RenderedImage) -> ParityReport {
        report_from_lab(self.cw, self.ch, &self.rendered_lab(rendered), &self.lab)
    }

    /// [`Self::score`] plus the ΔE heatmap, aligning the render only once.
    pub fn score_with_diff(&self, rendered: &RenderedImage) -> (ParityReport, RgbImage) {
        let ours = self.rendered_lab(rendered);
        (
            report_from_lab(self.cw, self.ch, &ours, &self.lab),
            diff_from_lab(self.cw, self.ch, &ours, &self.lab),
        )
    }

    /// The render, aligned to this reference's comparison size, in Lab.
    fn rendered_lab(&self, rendered: &RenderedImage) -> Vec<[f32; 3]> {
        to_lab(&resize_linear(
            &rendered_to_linear(rendered),
            self.cw,
            self.ch,
        ))
    }
}

/// A grayscale ΔE heatmap at the comparison size: brighter = larger perceptual
/// difference. Saturates at [`DIFF_FULL_SCALE`] ΔE so regional errors stay
/// visible. Handy for eyeballing *where* a render diverges from the reference.
pub fn diff_image(
    rendered: &RenderedImage,
    reference: &RgbImage,
    opts: &ParityOptions,
) -> RgbImage {
    let r = Reference::new(reference, opts);
    diff_from_lab(r.cw, r.ch, &r.rendered_lab(rendered), &r.lab)
}

/// Both [`compare`] and [`diff_image`] in one pass — aligns (decode + resize +
/// Lab, the dominant cost) only once. Prefer this when you need both.
pub fn compare_with_diff(
    rendered: &RenderedImage,
    reference: &RgbImage,
    opts: &ParityOptions,
) -> (ParityReport, RgbImage) {
    Reference::new(reference, opts).score_with_diff(rendered)
}

/// ΔE76: Euclidean distance between two CIELAB triples.
fn delta_e(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// ΔE that maps to full white in [`diff_from_lab`] (a large, obvious difference).
const DIFF_FULL_SCALE: f32 = 25.0;

/// Summarize the per-pixel Lab difference into a [`ParityReport`]. Shared with
/// the `micro` crop metrics, which compare 1:1 instead of at a common size.
pub(crate) fn report_from_lab(
    cw: u32,
    ch: u32,
    ours: &[[f32; 3]],
    theirs: &[[f32; 3]],
) -> ParityReport {
    let n = ours.len().max(1) as f32;
    let mut sum_de = 0.0f32;
    let mut sum_dl2 = 0.0f32;
    let mut sum_dab2 = 0.0f32;
    let mut max_de = 0.0f32;
    let mut all_de: Vec<f32> = Vec::with_capacity(ours.len());
    for (a, b) in ours.iter().zip(theirs) {
        let dl2 = (a[0] - b[0]).powi(2);
        let dab2 = (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);
        let de = (dl2 + dab2).sqrt();
        sum_de += de;
        sum_dl2 += dl2;
        sum_dab2 += dab2;
        max_de = max_de.max(de);
        all_de.push(de);
    }
    // p95: partition around the 95th-percentile index (O(n)); no full sort needed.
    let p95 = if all_de.is_empty() {
        0.0
    } else {
        let k = ((all_de.len() as f32 * 0.95) as usize).min(all_de.len() - 1);
        *all_de
            .select_nth_unstable_by(k, |x, y| x.partial_cmp(y).unwrap())
            .1
    };

    ParityReport {
        compare_width: cw,
        compare_height: ch,
        delta_e_mean: sum_de / n,
        delta_e_p95: p95,
        delta_e_max: max_de,
        luma_rms: (sum_dl2 / n).sqrt(),
        chroma_rms: (sum_dab2 / n).sqrt(),
    }
}

/// Render the per-pixel Lab difference as a grayscale ΔE heatmap.
fn diff_from_lab(cw: u32, ch: u32, ours: &[[f32; 3]], theirs: &[[f32; 3]]) -> RgbImage {
    let mut out = RgbImage::new(cw, ch);
    for (px, (&a, &b)) in out.pixels_mut().zip(ours.iter().zip(theirs)) {
        let v = (delta_e(a, b) / DIFF_FULL_SCALE).clamp(0.0, 1.0);
        let g = (v * 255.0 + 0.5) as u8;
        *px = Rgb([g, g, g]);
    }
    out
}

/// Downscale a reference render for storage as a compact fixture, using the
/// **same linear-light Triangle resize** the comparison itself uses — so
/// scoring against the prepared copy gives (nearly) the same numbers as
/// scoring against the full-resolution original, at a fraction of the bytes.
/// `max_dim` should stay comfortably above [`ParityOptions::compare_dim`].
pub fn prepare_reference(reference: &RgbImage, max_dim: u32) -> RgbImage {
    let (w, h) = compare_size(reference.width(), reference.height(), max_dim);
    let lin = resize_linear(&reference_to_linear(reference), w, h);
    let mut out = RgbImage::new(w, h);
    for (dst, src) in out.pixels_mut().zip(lin.pixels()) {
        *dst = Rgb(src.0.map(|c| (color::srgb_gamma(c) * 255.0 + 0.5) as u8));
    }
    out
}

/// Per-pixel CIELAB of a linear-light image.
fn to_lab(img: &LinearImage) -> Vec<[f32; 3]> {
    img.pixels()
        .map(|p| color::linear_srgb_to_lab(p.0))
        .collect()
}

/// Comparison size: the reference aspect ratio scaled so its longer side is
/// `compare_dim`, never upscaling past the reference's own resolution.
fn compare_size(ref_w: u32, ref_h: u32, compare_dim: u32) -> (u32, u32) {
    let longer = ref_w.max(ref_h).max(1);
    let scale = (compare_dim as f32 / longer as f32).min(1.0);
    let w = ((ref_w as f32 * scale).round() as u32).max(1);
    let h = ((ref_h as f32 * scale).round() as u32).max(1);
    (w, h)
}

fn resize_linear(img: &LinearImage, w: u32, h: u32) -> LinearImage {
    image::imageops::resize(img, w, h, FilterType::Triangle)
}

/// An sRGB-encoded 8-bit pixel → linear-light `Rgb<f32>`.
fn srgb8_to_linear(p: [u8; 3]) -> Rgb<f32> {
    Rgb(p.map(|c| color::srgb_linearize(c as f32 / 255.0)))
}

/// Our RGBA8 (sRGB-encoded) output → linear RGB.
fn rendered_to_linear(img: &RenderedImage) -> LinearImage {
    ImageBuffer::from_fn(img.width as u32, img.height as u32, |x, y| {
        let i = (y as usize * img.width + x as usize) * 4;
        srgb8_to_linear([img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]])
    })
}

/// Reference RGB8 (sRGB-encoded) → linear RGB.
fn reference_to_linear(img: &RgbImage) -> LinearImage {
    ImageBuffer::from_fn(img.width(), img.height(), |x, y| {
        srgb8_to_linear(img.get_pixel(x, y).0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a flat RGBA8 RenderedImage of one sRGB color.
    fn solid_rendered(w: usize, h: usize, rgb: [u8; 3]) -> RenderedImage {
        let mut rgba = Vec::with_capacity(w * h * 4);
        for _ in 0..w * h {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        RenderedImage {
            width: w,
            height: h,
            rgba,
        }
    }

    fn solid_reference(w: u32, h: u32, rgb: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(w, h, Rgb(rgb))
    }

    #[test]
    fn identical_images_have_zero_delta() {
        let ours = solid_rendered(64, 48, [120, 80, 200]);
        let theirs = solid_reference(64, 48, [120, 80, 200]);
        let r = compare(&ours, &theirs, &ParityOptions::default());
        assert!(r.delta_e_mean < 1e-3, "{r:?}");
        assert!(r.luma_rms < 1e-3 && r.chroma_rms < 1e-3, "{r:?}");
    }

    #[test]
    fn brightness_difference_is_tone_not_chroma() {
        // Two neutral grays differing only in lightness: error is all ΔL*,
        // negligible Δa*b*.
        let ours = solid_rendered(40, 40, [100, 100, 100]);
        let theirs = solid_reference(40, 40, [160, 160, 160]);
        let r = compare(&ours, &theirs, &ParityOptions::default());
        assert!(r.luma_rms > 5.0, "expected real tone error: {r:?}");
        assert!(
            r.chroma_rms < 1.0,
            "neutral diff should be ~no chroma: {r:?}"
        );
    }

    #[test]
    fn color_cast_difference_shows_as_chroma() {
        // Same lightness ballpark, different hue → chroma error dominates.
        let ours = solid_rendered(40, 40, [180, 120, 120]);
        let theirs = solid_reference(40, 40, [120, 120, 180]);
        let r = compare(&ours, &theirs, &ParityOptions::default());
        assert!(r.chroma_rms > 5.0, "expected real color error: {r:?}");
    }

    #[test]
    fn differing_dimensions_still_compare() {
        // Our render and the reference need not share dimensions; both resize to
        // a common size. Same color → still ~zero delta.
        let ours = solid_rendered(100, 75, [200, 50, 50]);
        let theirs = solid_reference(800, 600, [200, 50, 50]);
        let r = compare(&ours, &theirs, &ParityOptions::default());
        assert!(r.delta_e_mean < 1.0, "{r:?}");
        assert!(r.compare_width.max(r.compare_height) <= 512);
    }

    #[test]
    fn compare_size_preserves_aspect_and_never_upscales() {
        assert_eq!(compare_size(8640, 5760, 512), (512, 341));
        assert_eq!(compare_size(100, 50, 512), (100, 50)); // smaller than dim
    }

    #[test]
    fn diff_heatmap_is_black_when_identical_and_bright_when_far_off() {
        let ours = solid_rendered(64, 48, [120, 80, 200]);
        let opts = ParityOptions::default();
        let (r, diff) = compare_with_diff(&ours, &solid_reference(64, 48, [120, 80, 200]), &opts);
        assert!(r.delta_e_mean < 1e-3, "{r:?}");
        assert!(diff.pixels().all(|p| p.0[0] <= 1), "identical → black map");
        let diff = diff_image(&ours, &solid_reference(64, 48, [10, 200, 30]), &opts);
        assert!(
            diff.pixels().all(|p| p.0[0] > 50),
            "gross error → bright map"
        );
    }

    #[test]
    fn reference_reports_its_comparison_size_and_scores_like_compare() {
        let ours = solid_rendered(100, 75, [200, 50, 50]);
        let theirs = solid_reference(800, 600, [200, 50, 50]);
        let opts = ParityOptions::default();
        let r = Reference::new(&theirs, &opts);
        assert_eq!(r.compare_size(), (512, 384));
        let (score, _) = r.score_with_diff(&ours);
        assert!(score.delta_e_mean < 1.0, "{score:?}");
    }

    #[test]
    fn prepared_reference_scores_like_the_full_resolution_original() {
        let ours = solid_rendered(100, 75, [90, 140, 60]);
        let full = solid_reference(1600, 1200, [80, 130, 70]);
        let prepared = prepare_reference(&full, 1024);
        assert_eq!((prepared.width(), prepared.height()), (1024, 768));
        let opts = ParityOptions::default();
        let a = compare(&ours, &full, &opts);
        let b = compare(&ours, &prepared, &opts);
        assert!(
            (a.delta_e_mean - b.delta_e_mean).abs() < 0.1,
            "{a:?} vs {b:?}"
        );
    }
}
