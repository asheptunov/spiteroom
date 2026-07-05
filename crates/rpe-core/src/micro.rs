//! **Micro-detail metrics**: measurement for the artifacts the [`parity`]
//! metric is deliberately blind to.
//!
//! [`parity`] resizes both images to a common ~512px size, which absorbs
//! demosaic and resampling differences — exactly the noise, false color, and
//! sharpness differences that noise-control work (#89) targets. This module
//! measures those instead, two ways:
//!
//!   * **1:1 crop parity** ([`compare_crop`], [`register_origin`]) — score a
//!     region render against the *same-size crop* of a full-resolution
//!     reference export, per pixel with no resize. Sees every speckle.
//!   * **No-reference scores** ([`measure`]) — [`MicroReport`]'s
//!     `chroma_noise` / `false_color` / `luma_acutance`, computable for any
//!     image alone, so a render can be ratcheted (or fitted) without a
//!     reference and compared *score-vs-score* against one.
//!
//! Renders for these metrics come from [`RenderParams::region`]
//! (`crate::render`), which develops just the crop's sensor rectangle —
//! milliseconds instead of seconds per 50MP frame.
//!
//! [`parity`]: crate::parity

use image::RgbImage;

use crate::color;
use crate::parity::{self, ParityReport};
use crate::render::RenderedImage;

/// Tile size (pixels) for the flat/textured partition in [`measure`].
const TILE: usize = 16;

/// No-reference micro-detail scores for one image. All three are in CIELAB
/// units; lower `chroma_noise` / `false_color` is cleaner, higher
/// `luma_acutance` is sharper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicroReport {
    /// RMS high-pass chroma over **flat** tiles (the flattest quartile by L\*
    /// deviation): chroma variation where there's no texture to explain it —
    /// the high-ISO color-speckle artifact.
    pub chroma_noise: f32,
    /// RMS high-pass chroma over **textured** tiles (the top quartile by L\*
    /// gradient energy): chroma variation locked to luma detail — demosaic
    /// false color / moiré on fine repeating structure.
    pub false_color: f32,
    /// RMS Sobel gradient of L\* over the whole image: micro-contrast. Ratchets
    /// as a **lower** bound — denoising must not buy its wins by blurring luma.
    pub luma_acutance: f32,
}

/// Score a (region) render against the same-size crop of a full-resolution
/// reference at `origin` — per pixel, no resize. Panics if the crop falls
/// outside the reference: that's a fixture/crop-table bug that must fail
/// loudly, not skew a metric.
pub fn compare_crop(
    rendered: &RenderedImage,
    reference: &RgbImage,
    origin: (u32, u32),
) -> ParityReport {
    let (w, h) = (rendered.width as u32, rendered.height as u32);
    let ours = rendered_lab(rendered);
    let theirs = reference_crop_lab(reference, origin, w, h);
    parity::report_from_lab(w, h, &ours, &theirs)
}

/// Find where `rendered` sits in `reference`: search origins within ±`search`
/// pixels of `origin` and return the one minimizing the L\* SSD. Absorbs the
/// small, rigid disagreement between our roi origin and the reference
/// export's framing; content decides, so it needs a non-flat crop.
pub fn register_origin(
    rendered: &RenderedImage,
    reference: &RgbImage,
    origin: (u32, u32),
    search: u32,
) -> (u32, u32) {
    let (w, h) = (rendered.width as u32, rendered.height as u32);
    let x_lo = origin.0.saturating_sub(search);
    let y_lo = origin.1.saturating_sub(search);
    let x_hi = (origin.0 + search).min(reference.width().saturating_sub(w));
    let y_hi = (origin.1 + search).min(reference.height().saturating_sub(h));
    if x_hi < x_lo || y_hi < y_lo {
        return origin; // crop doesn't fit anywhere in the window
    }
    // Convert the whole search window's L* once; every candidate origin is
    // then just a shifted view — not a fresh per-candidate Lab conversion of
    // the full crop, which would dominate a fitter's inner loop.
    let (ww, wh) = ((x_hi - x_lo + w) as usize, (y_hi - y_lo + h) as usize);
    let mut window = Vec::with_capacity(ww * wh);
    for y in 0..wh as u32 {
        for x in 0..ww as u32 {
            window.push(color::srgb8_to_lab(reference.get_pixel(x_lo + x, y_lo + y).0)[0]);
        }
    }
    let ours: Vec<f32> = rendered_lab(rendered).iter().map(|lab| lab[0]).collect();
    let mut best = (origin, f64::INFINITY);
    for y in y_lo..=y_hi {
        for x in x_lo..=x_hi {
            let (ox, oy) = ((x - x_lo) as usize, (y - y_lo) as usize);
            let mut ssd = 0.0f64;
            for row in 0..h as usize {
                let win = &window[(oy + row) * ww + ox..][..w as usize];
                let ours = &ours[row * w as usize..][..w as usize];
                ssd += ours
                    .iter()
                    .zip(win)
                    .map(|(a, b)| (a - b) as f64 * (a - b) as f64)
                    .sum::<f64>();
            }
            if ssd < best.1 {
                best = ((x, y), ssd);
            }
        }
    }
    best.0
}

/// No-reference micro-detail scores of a render. See [`MicroReport`].
pub fn measure(img: &RenderedImage) -> MicroReport {
    measure_lab(&rendered_lab(img), img.width, img.height)
}

/// [`measure`] for a reference image (or a crop of one) — so a render's scores
/// can be compared against what the reference itself measures.
pub fn measure_reference(img: &RgbImage) -> MicroReport {
    let lab = reference_crop_lab(img, (0, 0), img.width(), img.height());
    measure_lab(&lab, img.width() as usize, img.height() as usize)
}

fn measure_lab(lab: &[[f32; 3]], w: usize, h: usize) -> MicroReport {
    // Per-pixel high-pass chroma energy (Δa*² + Δb*² against the 3×3 mean)
    // and L* Sobel energy, interior pixels only.
    let mut chroma_hp = vec![0.0f32; w * h];
    let mut sobel2 = vec![0.0f32; w * h];
    let mut sobel2_sum = 0.0f64;
    for y in 1..h.saturating_sub(1) {
        for x in 1..w - 1 {
            let at = |dx: isize, dy: isize| {
                lab[(y as isize + dy) as usize * w + (x as isize + dx) as usize]
            };
            let (mut ma, mut mb) = (0.0, 0.0);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let p = at(dx, dy);
                    ma += p[1];
                    mb += p[2];
                }
            }
            let p = at(0, 0);
            let (da, db) = (p[1] - ma / 9.0, p[2] - mb / 9.0);
            chroma_hp[y * w + x] = da * da + db * db;

            let l = |dx: isize, dy: isize| at(dx, dy)[0];
            let gx = (l(1, -1) + 2.0 * l(1, 0) + l(1, 1)) - (l(-1, -1) + 2.0 * l(-1, 0) + l(-1, 1));
            let gy = (l(-1, 1) + 2.0 * l(0, 1) + l(1, 1)) - (l(-1, -1) + 2.0 * l(0, -1) + l(1, -1));
            let g2 = gx * gx + gy * gy;
            sobel2[y * w + x] = g2;
            sobel2_sum += g2 as f64;
        }
    }
    let interior = ((w.saturating_sub(2)) * (h.saturating_sub(2))).max(1);
    let luma_acutance = (sobel2_sum / interior as f64).sqrt() as f32;

    // Partition full TILE×TILE tiles by content: L* std (flatness) picks the
    // tiles where high-pass chroma can only be noise; Sobel energy (texture)
    // picks the ones where it rides luma detail — false color / moiré.
    struct Tile {
        l_std: f32,
        sobel: f32,
        chroma_rms: f32,
    }
    let mut tiles = Vec::new();
    for ty in 0..h / TILE {
        for tx in 0..w / TILE {
            let (mut sl, mut sl2, mut sg, mut sc) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for y in ty * TILE..(ty + 1) * TILE {
                for x in tx * TILE..(tx + 1) * TILE {
                    let l = lab[y * w + x][0] as f64;
                    sl += l;
                    sl2 += l * l;
                    sg += sobel2[y * w + x] as f64;
                    sc += chroma_hp[y * w + x] as f64;
                }
            }
            let n = (TILE * TILE) as f64;
            tiles.push(Tile {
                l_std: ((sl2 / n - (sl / n).powi(2)).max(0.0)).sqrt() as f32,
                sobel: (sg / n) as f32,
                chroma_rms: (sc / n).sqrt() as f32,
            });
        }
    }
    if tiles.is_empty() {
        return MicroReport {
            chroma_noise: 0.0,
            false_color: 0.0,
            luma_acutance,
        };
    }
    let quartile = (tiles.len() / 4).max(1);
    let mean_chroma_of = |idx: &[usize]| -> f32 {
        idx.iter().map(|&i| tiles[i].chroma_rms).sum::<f32>() / idx.len() as f32
    };
    let mut by_flat: Vec<usize> = (0..tiles.len()).collect();
    by_flat.sort_by(|&a, &b| tiles[a].l_std.total_cmp(&tiles[b].l_std));
    let mut by_texture: Vec<usize> = (0..tiles.len()).collect();
    by_texture.sort_by(|&a, &b| tiles[b].sobel.total_cmp(&tiles[a].sobel));

    MicroReport {
        chroma_noise: mean_chroma_of(&by_flat[..quartile]),
        false_color: mean_chroma_of(&by_texture[..quartile]),
        luma_acutance,
    }
}

/// Our RGBA8 (sRGB-encoded) render → per-pixel CIELAB at native size.
fn rendered_lab(img: &RenderedImage) -> Vec<[f32; 3]> {
    img.rgba
        .chunks_exact(4)
        .map(|px| color::srgb8_to_lab([px[0], px[1], px[2]]))
        .collect()
}

/// A `w`×`h` crop of a reference RGB8 image at `origin` → per-pixel CIELAB.
/// Panics when the crop falls outside the reference (fixture bug).
fn reference_crop_lab(img: &RgbImage, origin: (u32, u32), w: u32, h: u32) -> Vec<[f32; 3]> {
    assert!(
        origin.0 + w <= img.width() && origin.1 + h <= img.height(),
        "crop {w}x{h}@{origin:?} outside reference {}x{}",
        img.width(),
        img.height()
    );
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            out.push(color::srgb8_to_lab(
                img.get_pixel(origin.0 + x, origin.1 + y).0,
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    const W: usize = 96;
    const H: usize = 96;

    /// Tiny deterministic LCG so tests are reproducible without an RNG dep.
    struct Lcg(u32);
    impl Lcg {
        /// Uniform-ish in [-1, 1].
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            (self.0 >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        }
    }

    fn image_from_fn(f: impl Fn(usize, usize) -> [u8; 3]) -> RenderedImage {
        let mut rgba = Vec::with_capacity(W * H * 4);
        for y in 0..H {
            for x in 0..W {
                let [r, g, b] = f(x, y);
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        RenderedImage {
            width: W,
            height: H,
            rgba,
        }
    }

    fn noisy(chroma: bool) -> RenderedImage {
        let mut rng = Lcg(7);
        let mut noise = vec![0i16; W * H];
        for n in noise.iter_mut() {
            *n = (rng.next() * 20.0) as i16;
        }
        image_from_fn(|x, y| {
            let n = noise[y * W + x];
            let v = |base: i16, k: i16| (base + k * n).clamp(0, 255) as u8;
            if chroma {
                [v(128, 1), 128, v(128, -1)] // opposing R/B swings: pure chroma
            } else {
                [v(128, 1), v(128, 1), v(128, 1)] // equal swings: pure luma
            }
        })
    }

    #[test]
    fn chroma_noise_sees_chroma_speckle_not_luma_grain() {
        let chroma = measure(&noisy(true));
        let luma = measure(&noisy(false));
        assert!(
            chroma.chroma_noise > 3.0 * luma.chroma_noise.max(0.05),
            "chroma speckle {chroma:?} should dominate luma grain {luma:?}"
        );
    }

    #[test]
    fn false_color_sees_chroma_riding_luma_texture() {
        // 4px luma stripes; the "false color" variant tints bright stripes red
        // and dark stripes blue (chroma locked to texture, like moiré).
        let stripes = |tinted: bool| {
            image_from_fn(move |x, _| {
                let bright = (x / 4) % 2 == 0;
                let base = if bright { 170u8 } else { 90 };
                if tinted {
                    let t = 20;
                    if bright {
                        [base + t, base, base - t]
                    } else {
                        [base - t, base, base + t]
                    }
                } else {
                    [base, base, base]
                }
            })
        };
        let tinted = measure(&stripes(true));
        let gray = measure(&stripes(false));
        assert!(
            tinted.false_color > 3.0 * gray.false_color.max(0.05),
            "tinted {tinted:?} vs gray {gray:?}"
        );
    }

    #[test]
    fn acutance_drops_when_edges_soften() {
        // Same stripe pattern, hard edges vs a linear 8px ramp between levels.
        let sharp = image_from_fn(|x, _| {
            let v = if (x / 8) % 2 == 0 { 170u8 } else { 90 };
            [v, v, v]
        });
        let soft = image_from_fn(|x, _| {
            let t = (x % 16) as f32 / 16.0;
            let tri = if t < 0.5 { t * 2.0 } else { 2.0 - t * 2.0 };
            let v = (90.0 + 80.0 * tri) as u8;
            [v, v, v]
        });
        let sharp = measure(&sharp);
        let soft = measure(&soft);
        assert!(
            sharp.luma_acutance > 1.5 * soft.luma_acutance,
            "sharp {sharp:?} vs soft {soft:?}"
        );
    }

    #[test]
    fn flat_image_scores_zero_noise() {
        let flat = measure(&image_from_fn(|_, _| [128, 128, 128]));
        assert!(
            flat.chroma_noise < 1e-3 && flat.false_color < 1e-3,
            "{flat:?}"
        );
        assert!(flat.luma_acutance < 1e-3, "{flat:?}");
    }

    /// A reference canvas with `rendered`'s pixels blitted at `origin`, gray
    /// elsewhere.
    fn canvas_with(rendered: &RenderedImage, origin: (u32, u32)) -> RgbImage {
        let mut canvas = RgbImage::from_pixel(160, 160, Rgb([128, 128, 128]));
        for y in 0..rendered.height {
            for x in 0..rendered.width {
                let i = (y * rendered.width + x) * 4;
                canvas.put_pixel(
                    origin.0 + x as u32,
                    origin.1 + y as u32,
                    Rgb([rendered.rgba[i], rendered.rgba[i + 1], rendered.rgba[i + 2]]),
                );
            }
        }
        canvas
    }

    #[test]
    fn register_origin_recovers_a_known_shift() {
        // Content with unambiguous structure in both axes.
        let rendered = image_from_fn(|x, y| {
            let v = ((x * 5 + y * 3) % 255) as u8;
            [v, v.wrapping_add(40), v.wrapping_add(80)]
        });
        let reference = canvas_with(&rendered, (23, 41));
        // Start the search 3px off in each axis.
        assert_eq!(
            register_origin(&rendered, &reference, (20, 44), 5),
            (23, 41)
        );
    }

    #[test]
    fn compare_crop_is_zero_at_the_right_origin_and_grows_off_it() {
        let rendered = image_from_fn(|x, y| {
            let v = ((x * 7 + y * 11) % 200) as u8;
            [v, 255 - v, v / 2]
        });
        let reference = canvas_with(&rendered, (10, 12));
        let aligned = compare_crop(&rendered, &reference, (10, 12));
        assert!(aligned.delta_e_mean < 1e-3, "{aligned:?}");
        let off = compare_crop(&rendered, &reference, (12, 12));
        assert!(off.delta_e_mean > 1.0, "misaligned should score: {off:?}");
    }

    #[test]
    #[should_panic(expected = "outside reference")]
    fn compare_crop_rejects_out_of_bounds() {
        let rendered = image_from_fn(|_, _| [128, 128, 128]);
        let reference = RgbImage::from_pixel(64, 64, Rgb([128, 128, 128]));
        compare_crop(&rendered, &reference, (0, 0));
    }
}
