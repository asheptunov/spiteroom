//! Plain measurements of a picture. No model looks at the photo: every number
//! here comes from arithmetic on its pixels.

use serde::{Deserialize, Serialize};

/// Brightness of each pixel, `0..=1`, in the encoding the screen shows.
pub struct Luma {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl Luma {
    /// Average whole blocks of pixels until the longer side fits `max_long`.
    pub fn from_rgba(width: usize, height: usize, rgba: &[u8], max_long: usize) -> Luma {
        let step = width.max(height).div_ceil(max_long.max(1)).max(1);
        let (w, h) = (width / step, height / step);
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                for by in 0..step {
                    let row = ((y * step + by) * width + x * step) * 4;
                    for px in rgba[row..row + step * 4].chunks_exact(4) {
                        sum += luma(px);
                    }
                }
                data.push(sum / (step * step) as f32);
            }
        }
        Luma {
            width: w,
            height: h,
            data,
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.width + x]
    }

    /// Fine detail in the most detailed parts of the frame. Scoring only those
    /// keeps a soft background from counting against a sharp subject.
    ///
    /// Compare it between similar photos only: its size depends on the scene.
    pub fn sharpness(&self) -> f32 {
        const ACROSS: usize = 16;
        const DOWN: usize = 12;
        if self.width < ACROSS * 4 || self.height < DOWN * 4 {
            return 0.0;
        }
        let soft = self.blurred();
        let (tw, th) = (self.width / ACROSS, self.height / DOWN);
        let mut tiles = Vec::with_capacity(ACROSS * DOWN);
        for ty in 0..DOWN {
            for tx in 0..ACROSS {
                let (mut energy, mut mean, mut n) = (0.0, 0.0, 0.0);
                for y in (ty * th).max(1)..((ty + 1) * th).min(self.height - 1) {
                    for x in (tx * tw).max(1)..((tx + 1) * tw).min(self.width - 1) {
                        let edge = 4.0 * soft.at(x, y)
                            - soft.at(x - 1, y)
                            - soft.at(x + 1, y)
                            - soft.at(x, y - 1)
                            - soft.at(x, y + 1);
                        // The fourth power favors a few strong edges over even grain.
                        energy += edge.powi(4);
                        mean += soft.at(x, y);
                        n += 1.0;
                    }
                }
                tiles.push((energy / n).powf(0.25) / (mean / n + 0.05));
            }
        }
        tiles.sort_by(|a, b| b.total_cmp(a));
        let top = tiles.len() / 10;
        1000.0 * tiles[..top].iter().sum::<f32>() / top as f32
    }

    /// A 3×3 average, so single-pixel noise does not read as detail.
    fn blurred(&self) -> Luma {
        let mut data = self.data.clone();
        for y in 1..self.height.saturating_sub(1) {
            for x in 1..self.width - 1 {
                let mut sum = 0.0;
                for dy in 0..3 {
                    for dx in 0..3 {
                        sum += self.at(x + dx - 1, y + dy - 1);
                    }
                }
                data[y * self.width + x] = sum / 9.0;
            }
        }
        Luma { data, ..*self }
    }

    /// 64 bits describing the layout of light and dark. Similar framing gives
    /// similar bits.
    pub fn layout(&self) -> u64 {
        let cell = |cx: usize, cy: usize| {
            let (x0, x1) = (cx * self.width / 9, (cx + 1) * self.width / 9);
            let (y0, y1) = (cy * self.height / 8, (cy + 1) * self.height / 8);
            let mut sum = 0.0;
            for y in y0..y1 {
                sum += self.data[y * self.width + x0..y * self.width + x1]
                    .iter()
                    .sum::<f32>();
            }
            sum / ((x1 - x0) * (y1 - y0)).max(1) as f32
        };
        let mut bits = 0;
        for y in 0..8 {
            for x in 0..8 {
                bits = bits << 1 | u64::from(cell(x, y) > cell(x + 1, y));
            }
        }
        bits
    }
}

fn luma(px: &[u8]) -> f32 {
    (0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32) / 255.0
}

/// How bright a picture is and what it has lost at either end.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Tone {
    /// Middle brightness, `0..=1`.
    pub median: f32,
    /// Brightness that 95% of the picture stays under.
    pub p95: f32,
    /// Share of the picture that is pure white.
    pub blown: f32,
    /// Share of the picture that is black or nearly so.
    pub crushed: f32,
}

impl Tone {
    pub fn of(rgba: &[u8]) -> Tone {
        let mut bins = [0u32; 256];
        let mut blown = 0u32;
        for px in rgba.chunks_exact(4) {
            bins[((luma(px) * 255.0) as usize).min(255)] += 1;
            blown += u32::from(px[..3].iter().all(|&v| v >= 253));
        }
        let total = (rgba.len() / 4).max(1) as f32;
        let percentile = |share: f32| {
            let mut left = share * total;
            bins.iter()
                .position(|&n| {
                    left -= n as f32;
                    left <= 0.0
                })
                .unwrap_or(255) as f32
                / 255.0
        };
        Tone {
            median: percentile(0.5),
            p95: percentile(0.95),
            blown: blown as f32 / total,
            crushed: bins[..5].iter().sum::<u32>() as f32 / total,
        }
    }
}

/// Grain left in a flat part of a picture, in steps of an 8-bit channel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Noise {
    pub luminance: f32,
    pub color: f32,
}

impl Noise {
    pub fn of(width: usize, height: usize, rgba: &[u8]) -> Noise {
        let plane = |f: fn(&[u8]) -> f32| rgba.chunks_exact(4).map(f).collect::<Vec<f32>>();
        let y = plane(|p| luma(p) * 255.0);
        // Demosaicing spreads color noise over neighbors, so look at it in 2×2 blocks.
        let coarse = |p: Vec<f32>| {
            let (w, h) = (width / 2, height / 2);
            let mut out = Vec::with_capacity(w * h);
            for r in 0..h {
                for c in 0..w {
                    let i = r * 2 * width + c * 2;
                    out.push((p[i] + p[i + 1] + p[i + width] + p[i + width + 1]) / 4.0);
                }
            }
            grain(w, h, &out)
        };
        let blue = coarse(plane(|p| p[2] as f32 - luma(p) * 255.0));
        let red = coarse(plane(|p| p[0] as f32 - luma(p) * 255.0));
        Noise {
            luminance: grain(width, height, &y),
            color: blue.max(red),
        }
    }
}

/// Immerkær's fast noise estimate: a filter that ignores smooth gradients.
fn grain(w: usize, h: usize, p: &[f32]) -> f32 {
    if w < 3 || h < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let corners = p[i - w - 1] + p[i - w + 1] + p[i + w - 1] + p[i + w + 1];
            let sides = p[i - w] + p[i + w] + p[i - 1] + p[i + 1];
            sum += (corners - 2.0 * sides + 4.0 * p[i]).abs();
        }
    }
    (std::f32::consts::FRAC_PI_2).sqrt() * sum / (6.0 * ((w - 2) * (h - 2)) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y).clamp(0.0, 255.0) as u8;
                out.extend([v, v, v, 255]);
            }
        }
        out
    }

    /// Repeatable pseudo-random values in -1..1.
    fn speckle(x: usize, y: usize) -> f32 {
        let n = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
        let n = (n ^ n >> 13).wrapping_mul(1_274_126_177);
        ((n ^ n >> 16) & 0xffff) as f32 / 32768.0 - 1.0
    }

    #[test]
    fn blur_lowers_sharpness_even_in_grainy_photos() {
        let score = |soft: f32, grain: f32| {
            let px = gray(640, 480, |x, y| {
                // Dark and light bars that meet in a ramp `2 * soft` pixels wide.
                let phase = (x % 80).abs_diff(40) as f32 - 20.0;
                128.0 + 90.0 * (phase / soft).clamp(-1.0, 1.0) + grain * speckle(x, y)
            });
            Luma::from_rgba(640, 480, &px, 2048).sharpness()
        };
        for grain in [0.0, 6.0, 15.0] {
            let (sharp, soft, softer) = (score(1.0, grain), score(3.0, grain), score(12.0, grain));
            assert!(sharp > 1.2 * soft, "grain {grain}: {sharp} {soft}");
            assert!(soft > softer, "grain {grain}: {soft} {softer}");
        }
    }
    #[test]
    fn a_sharp_subject_on_a_soft_background_still_scores_as_sharp() {
        let bars = |x: usize| if x % 8 < 4 { 40.0 } else { 210.0 };
        let all = gray(640, 480, |x, _| bars(x));
        let some = gray(640, 480, |x, y| {
            if (200..420).contains(&x) && (140..340).contains(&y) {
                bars(x)
            } else {
                120.0
            }
        });
        let (all, some) = (
            Luma::from_rgba(640, 480, &all, 2048).sharpness(),
            Luma::from_rgba(640, 480, &some, 2048).sharpness(),
        );
        assert!(some > 0.7 * all, "{some} vs {all}");
    }

    #[test]
    fn layout_survives_a_brightness_change_but_not_a_new_scene() {
        let scene = |gain: f32| gray(360, 240, move |x, y| gain * ((x / 40 + y / 60) % 3) as f32);
        let other = gray(360, 240, |x, y| 60.0 * ((x / 60 + y / 20) % 4) as f32);
        let of = |px: &[u8]| Luma::from_rgba(360, 240, px, 2048).layout();
        let far = |a: u64, b: u64| (a ^ b).count_ones();
        assert!(far(of(&scene(50.0)), of(&scene(80.0))) <= 2);
        assert!(far(of(&scene(50.0)), of(&other)) > 12);
    }

    #[test]
    fn tone_reports_brightness_and_lost_highlights() {
        let px = gray(100, 100, |x, _| if x < 10 { 255.0 } else { 64.0 });
        let tone = Tone::of(&px);
        assert!((tone.median - 0.25).abs() < 0.01, "{tone:?}");
        assert!((tone.blown - 0.1).abs() < 0.001, "{tone:?}");
        assert_eq!(tone.crushed, 0.0);
    }

    #[test]
    fn noise_tracks_grain_and_ignores_a_smooth_gradient() {
        let smooth = gray(200, 200, |x, _| x as f32);
        assert!(Noise::of(200, 200, &smooth).luminance < 0.5);
        let grain = |amount: f32| {
            let px = gray(200, 200, |x, y| 128.0 + amount * speckle(x, y));
            Noise::of(200, 200, &px)
        };
        assert!(grain(20.0).luminance > 1.7 * grain(10.0).luminance);
        assert!(grain(20.0).color < 0.5, "gray grain has no color");
    }
}
