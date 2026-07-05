//! Built-in **chroma noise reduction** — the render pipeline's counterpart of
//! Lightroom's always-on Color NR = 25 default (#89).
//!
//! Sensor chroma noise is high-frequency; real scene chroma mostly isn't. So
//! the pass works on a **quarter-resolution** luma/chroma decomposition of
//! the whole frame: block-averaged `Y/Cr/Cb` planes (a 50MP frame yields
//! ~3MP planes — tens of MB, never a full-res intermediate), the chroma
//! planes smoothed by a [`guided_filter`] with the luma plane as its edge
//! guide (edges luma can see stay put; speckle that luma can't explain is
//! flattened). The hot loop then recombines each full-res pixel's **own**
//! luma with the smoothed chroma sampled bilinearly ([`ChromaNr::apply`]) —
//! luma noise is deliberately untouched, matching Lightroom's default (its
//! luminance NR is 0; its renders keep visible grain but no color speckle).
//!
//! Runs in linear camera RGB right after demosaic, before white balance:
//! that keeps it inside the edit-invariant pipeline head (#83's planned
//! preview cache), and sensor noise statistics live in camera space, so the
//! fitted [`Calibration`] strength stays meaningful under any WB/exposure.

use rayon::prelude::*;

use crate::calibration::Calibration;

/// Full-res pixels per quarter-res plane sample (per axis).
const SCALE: usize = 4;

/// The prepared pass: smoothed quarter-res chroma planes over the roi, ready
/// for per-pixel recombination in the render hot loop.
pub(crate) struct ChromaNr {
    /// Mosaic coords of the roi origin (plane sample (0,0) covers this).
    x0: usize,
    y0: usize,
    /// Quarter-res plane dimensions.
    qw: usize,
    qh: usize,
    /// Guided-filtered chroma planes (`Cr = r'−Y`, `Cb = b'−Y` in the
    /// as-shot-neutralized space below).
    cr: Vec<f32>,
    cb: Vec<f32>,
    /// As-shot WB gains `[r, b]` (relative to green). In raw camera RGB the
    /// neutral axis is *not* R=G=B — a gray object sits at ~(1/wbr, 1, 1/wbb)
    /// — so decomposing there misfiles luma noise as chroma (it then becomes
    /// Lab chroma noise once real WB multiplies the channels apart) and, on
    /// saturated content, real luminance structure as chroma (which
    /// smoothing would destroy). Scaling R/B by the **as-shot** gains first
    /// aligns grays with the Y axis while staying edit-invariant (the gains
    /// are metadata, not a develop setting), so the pass remains cacheable
    /// pre-WB (#83).
    wb: [f32; 2],
    strength: f32,
}

impl ChromaNr {
    /// Build the smoothed chroma planes for `roi` (mosaic coords). `sample`
    /// block-averages linear camera RGB at a mosaic position — the same
    /// artifact-free path the preview demosaic uses; `wb` is the as-shot
    /// `[r, b]` gain relative to green (see the field docs). Returns `None`
    /// when the calibration disables the pass.
    pub(crate) fn build(
        roi: (usize, usize, usize, usize),
        wb: [f32; 2],
        calib: &Calibration,
        sample: impl Fn(usize, usize) -> [f32; 3] + Sync,
    ) -> Option<ChromaNr> {
        let strength = calib.chroma_nr_strength.clamp(0.0, 1.0);
        if strength <= 0.0 {
            return None;
        }
        let (x0, y0, rw, rh) = roi;
        let (qw, qh) = (rw.div_ceil(SCALE).max(1), rh.div_ceil(SCALE).max(1));

        let mut y_plane = vec![0.0f32; qw * qh];
        let mut cr = vec![0.0f32; qw * qh];
        let mut cb = vec![0.0f32; qw * qh];
        y_plane
            .par_chunks_mut(qw)
            .zip(cr.par_chunks_mut(qw))
            .zip(cb.par_chunks_mut(qw))
            .enumerate()
            .for_each(|(j, ((yr, crr), cbr))| {
                for i in 0..qw {
                    let [r, g, b] = sample(x0 + i * SCALE, y0 + j * SCALE);
                    let (r, b) = (r * wb[0], b * wb[1]);
                    let y = (r + 2.0 * g + b) / 4.0;
                    yr[i] = y;
                    crr[i] = r - y;
                    cbr[i] = b - y;
                }
            });

        let radius = (calib.chroma_nr_radius.round() as usize).max(1);
        let eps = calib.chroma_nr_epsilon.max(1e-8);
        let cr = guided_filter(&y_plane, &cr, qw, qh, radius, eps);
        let cb = guided_filter(&y_plane, &cb, qw, qh, radius, eps);
        Some(ChromaNr {
            x0,
            y0,
            qw,
            qh,
            cr,
            cb,
            wb,
            strength,
        })
    }

    /// Recombine one full-res pixel (mosaic coords, linear camera RGB): keep
    /// the pixel's own luma, blend its chroma toward the smoothed planes.
    #[inline]
    pub(crate) fn apply(&self, x: usize, y: usize, cam: [f32; 3]) -> [f32; 3] {
        // Plane sample (i, j) is the mean of full-res pixels
        // [4i, 4i+3] × [4j, 4j+3], centered at (4i + 1.5, 4j + 1.5).
        let u = (((x - self.x0) as f32 - 1.5) / SCALE as f32).clamp(0.0, (self.qw - 1) as f32);
        let v = (((y - self.y0) as f32 - 1.5) / SCALE as f32).clamp(0.0, (self.qh - 1) as f32);
        let (i0, j0) = (u as usize, v as usize);
        let (i1, j1) = ((i0 + 1).min(self.qw - 1), (j0 + 1).min(self.qh - 1));
        let (fu, fv) = (u - i0 as f32, v - j0 as f32);
        let lerp2 = |p: &[f32]| -> f32 {
            let top = p[j0 * self.qw + i0] * (1.0 - fu) + p[j0 * self.qw + i1] * fu;
            let bot = p[j1 * self.qw + i0] * (1.0 - fu) + p[j1 * self.qw + i1] * fu;
            top * (1.0 - fv) + bot * fv
        };
        let (cr, cb) = (lerp2(&self.cr), lerp2(&self.cb));

        // Into the as-shot-neutralized space, keep the pixel's own luma, take
        // the smoothed chroma (inverted from Y = (r + 2g + b)/4, Cr = r − Y,
        // Cb = b − Y), and scale back out.
        let (rn, bn) = (cam[0] * self.wb[0], cam[2] * self.wb[1]);
        let y_pix = (rn + 2.0 * cam[1] + bn) / 4.0;
        let smoothed = [
            (y_pix + cr) / self.wb[0],
            y_pix - (cr + cb) / 2.0,
            (y_pix + cb) / self.wb[1],
        ];
        let s = self.strength;
        [
            (cam[0] + (smoothed[0] - cam[0]) * s).max(0.0),
            (cam[1] + (smoothed[1] - cam[1]) * s).max(0.0),
            (cam[2] + (smoothed[2] - cam[2]) * s).max(0.0),
        ]
    }
}

/// Separable box mean with radius `r` (window `2r+1`, clamped at borders and
/// normalized by the actual window size). O(n) via running sums.
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    // Horizontal pass, rows in parallel.
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src_row = &src[y * w..][..w];
        let mut acc = 0.0f32;
        let mut cnt = r.min(w);
        for v in &src_row[..cnt] {
            acc += v;
        }
        for x in 0..w {
            if x + r < w {
                acc += src_row[x + r];
                cnt += 1;
            }
            row[x] = acc / cnt as f32;
            if x >= r {
                acc -= src_row[x - r];
                cnt -= 1;
            }
        }
    });
    // Vertical pass: one running window of column sums, slid down the rows —
    // sequential but cache-friendly (row-major adds/removes whole rows).
    let mut out = vec![0.0f32; w * h];
    let mut acc = vec![0.0f32; w];
    let mut cnt = 0usize;
    for y in 0..r.min(h) {
        for (a, v) in acc.iter_mut().zip(&tmp[y * w..][..w]) {
            *a += v;
        }
        cnt += 1;
    }
    for y in 0..h {
        if y + r < h {
            for (a, v) in acc.iter_mut().zip(&tmp[(y + r) * w..][..w]) {
                *a += v;
            }
            cnt += 1;
        }
        let inv = 1.0 / cnt as f32;
        for (o, a) in out[y * w..][..w].iter_mut().zip(&acc) {
            *o = a * inv;
        }
        if y >= r {
            for (a, v) in acc.iter_mut().zip(&tmp[(y - r) * w..][..w]) {
                *a -= v;
            }
            cnt -= 1;
        }
    }
    out
}

/// He et al.'s guided filter: smooth `src` while keeping the edges `guide`
/// can see. Locally fits `q ≈ a·guide + b` over each `(2r+1)²` window; where
/// the guide varies well above `eps` the fit follows it (edges survive),
/// where it's flat the output collapses to the window mean (noise dies).
fn guided_filter(guide: &[f32], src: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
    let mul = |a: &[f32], b: &[f32]| -> Vec<f32> { a.iter().zip(b).map(|(x, y)| x * y).collect() };
    let mean_i = box_blur(guide, w, h, r);
    let mean_p = box_blur(src, w, h, r);
    let corr_ii = box_blur(&mul(guide, guide), w, h, r);
    let corr_ip = box_blur(&mul(guide, src), w, h, r);

    let mut a = vec![0.0f32; w * h];
    let mut b = vec![0.0f32; w * h];
    for i in 0..w * h {
        let var = (corr_ii[i] - mean_i[i] * mean_i[i]).max(0.0);
        let cov = corr_ip[i] - mean_i[i] * mean_p[i];
        a[i] = cov / (var + eps);
        b[i] = mean_p[i] - a[i] * mean_i[i];
    }
    let mean_a = box_blur(&a, w, h, r);
    let mean_b = box_blur(&b, w, h, r);
    (0..w * h)
        .map(|i| mean_a[i] * guide[i] + mean_b[i])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic noise in [-amp, amp] (LCG; no RNG dependency).
    fn noise(seed: u32, n: usize, amp: f32) -> Vec<f32> {
        let mut state = seed;
        (0..n)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                ((state >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0) * amp
            })
            .collect()
    }

    fn variance(v: &[f32]) -> f32 {
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32
    }

    #[test]
    fn box_blur_keeps_constants_exactly_including_borders() {
        let src = vec![0.7f32; 12 * 9];
        for (i, v) in box_blur(&src, 12, 9, 3).iter().enumerate() {
            assert!((v - 0.7).abs() < 1e-6, "pixel {i}: {v}");
        }
    }

    #[test]
    fn box_blur_averages_a_known_window() {
        // Single bright pixel: after radius-1 blur its 3×3 neighborhood holds
        // 1/9 each (interior), and mass is conserved up to border clamping.
        let (w, h) = (7, 7);
        let mut src = vec![0.0f32; w * h];
        src[3 * w + 3] = 9.0;
        let out = box_blur(&src, w, h, 1);
        for dy in -1..=1i32 {
            for dx in -1..=1i32 {
                let i = ((3 + dy) * w as i32 + 3 + dx) as usize;
                assert!((out[i] - 1.0).abs() < 1e-6, "at {dx},{dy}: {}", out[i]);
            }
        }
        assert_eq!(out[0], 0.0);
    }

    #[test]
    fn guided_filter_flattens_noise_on_a_flat_guide() {
        // Flat guide ⇒ a ≈ 0 everywhere ⇒ output collapses to window means.
        let (w, h) = (32, 32);
        let guide = vec![0.5f32; w * h];
        let src = noise(1, w * h, 0.2);
        let out = guided_filter(&guide, &src, w, h, 2, 1e-3);
        assert!(
            variance(&out) < variance(&src) / 10.0,
            "variance {} vs {}",
            variance(&out),
            variance(&src)
        );
    }

    #[test]
    fn guided_filter_keeps_edges_the_guide_can_see() {
        // A step present in both guide and src survives; compare the two
        // sides' means after filtering.
        let (w, h) = (32, 32);
        let step = |i: usize| if i % w < 16 { 0.2f32 } else { 0.8 };
        let guide: Vec<f32> = (0..w * h).map(step).collect();
        let src = guide.clone();
        let out = guided_filter(&guide, &src, w, h, 2, 1e-4);
        let left: f32 = (0..h).map(|y| out[y * w + 4]).sum::<f32>() / h as f32;
        let right: f32 = (0..h).map(|y| out[y * w + 27]).sum::<f32>() / h as f32;
        assert!(
            (left - 0.2).abs() < 0.02 && (right - 0.8).abs() < 0.02,
            "edge washed out: left {left}, right {right}"
        );
    }

    #[test]
    fn chroma_nr_flattens_chroma_speckle_but_not_luma() {
        // Synthetic sampler: flat gray + per-site chroma speckle (R up, B
        // down). Full NR must pull chroma back to ~neutral while apply()
        // preserves the pixel's own luma exactly.
        let n = noise(7, 64 * 64, 0.1);
        let sample = |x: usize, y: usize| -> [f32; 3] {
            let s = n[(y % 64) * 64 + (x % 64)];
            [0.5 + s, 0.5, 0.5 - s]
        };
        let calib = Calibration {
            chroma_nr_strength: 1.0,
            ..Default::default()
        };
        let nr = ChromaNr::build((0, 0, 256, 256), [1.0, 1.0], &calib, sample).expect("enabled");
        let mut spread = 0.0f32;
        for y in (8..248).step_by(7) {
            for x in (8..248).step_by(7) {
                let cam = sample(x, y);
                let out = nr.apply(x, y, cam);
                // Luma preserved exactly (chroma-only pass).
                let y_in = (cam[0] + 2.0 * cam[1] + cam[2]) / 4.0;
                let y_out = (out[0] + 2.0 * out[1] + out[2]) / 4.0;
                assert!((y_in - y_out).abs() < 1e-5, "luma moved: {y_in} → {y_out}");
                spread = spread.max((out[0] - out[2]).abs());
            }
        }
        // Speckle amplitude 0.2 in R−B terms; smoothed chroma should cut the
        // worst-case spread far below the input's.
        assert!(spread < 0.05, "chroma speckle survived: spread {spread}");
    }

    #[test]
    fn zero_strength_disables_the_pass() {
        let calib = Calibration {
            chroma_nr_strength: 0.0,
            ..Default::default()
        };
        assert!(ChromaNr::build((0, 0, 64, 64), [1.0, 1.0], &calib, |_, _| [0.5; 3]).is_none());
    }

    #[test]
    fn as_shot_weighting_treats_gray_objects_as_neutral() {
        // A gray object under as-shot gains (2.0, 1.5) produces camera RGB
        // (v/2, v, v/1.5) — the same noisy v in every channel, pure luma.
        // In the neutralized space that's chroma-zero everywhere, so the pass
        // must return the pixel exactly (luma noise is not its business).
        // Without the weighting this very field misfiles as chroma noise.
        let n = noise(3, 64 * 64, 0.1);
        let wb = [2.0f32, 1.5];
        let sample = move |x: usize, y: usize| -> [f32; 3] {
            let v = 0.5 + n[(y % 64) * 64 + (x % 64)];
            [v / wb[0], v, v / wb[1]]
        };
        let calib = Calibration {
            chroma_nr_strength: 1.0,
            ..Default::default()
        };
        let nr = ChromaNr::build((0, 0, 256, 256), wb, &calib, &sample).expect("enabled");
        for y in (5..250).step_by(11) {
            for x in (5..250).step_by(11) {
                let cam = sample(x, y);
                let out = nr.apply(x, y, cam);
                for ch in 0..3 {
                    assert!(
                        (out[ch] - cam[ch]).abs() < 1e-5,
                        "gray pixel moved at ({x},{y}) ch{ch}: {} → {}",
                        cam[ch],
                        out[ch]
                    );
                }
            }
        }
    }
}
