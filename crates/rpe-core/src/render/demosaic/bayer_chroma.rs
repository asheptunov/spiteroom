//! False-color median and radial Nyquist beat-moiré suppression for V2 Bayer
//! edge demosaic (#660, #668).
use super::super::OUTSIDE;

/// Pixels handled together, so that the compiler can use vector instructions.
const LANES: usize = 16;

/// The median of nine values in each lane, by a fixed exchange network.
#[inline]
fn median9(mut v: [[f32; LANES]; 9]) -> [f32; LANES] {
    const EXCHANGES: [(usize, usize); 19] = [
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 1),
        (3, 4),
        (6, 7),
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 3),
        (5, 8),
        (4, 7),
        (3, 6),
        (1, 4),
        (2, 5),
        (4, 7),
        (4, 2),
        (6, 4),
        (4, 2),
    ];
    for (a, b) in EXCHANGES {
        let (x, y) = (v[a], v[b]);
        for ((low, x), y) in v[a].iter_mut().zip(x).zip(y) {
            *low = if y < x { y } else { x };
        }
        for ((high, x), y) in v[b].iter_mut().zip(x).zip(y) {
            *high = if y < x { x } else { y };
        }
    }
    v[4]
}

/// The medians of the 3x3 blocks around `at..at + LANES`.
#[inline]
fn medians(buf: &[f32], at: usize, pitch: usize) -> [f32; LANES] {
    let mut block = [[0.0f32; LANES]; 9];
    for (n, values) in block.iter_mut().enumerate() {
        let from = at + n / 3 * pitch + n % 3 - pitch - 1;
        values.copy_from_slice(&buf[from..from + LANES]);
    }
    median9(block)
}

/// 3x3 median filter on raw color-difference planes `(cd_r, cd_b)` across
/// `6..bh-6` to suppress 1px Bayer phase zippers.
pub(in crate::render::demosaic) fn filter_color_diffs(
    data: &[f32],
    cd_r: &[f32],
    cd_b: &[f32],
    (pitch, bh): (usize, usize),
) -> [Vec<f32>; 2] {
    let mut fc_r = cd_r.to_vec();
    let mut fc_b = cd_b.to_vec();
    for v in 6..bh - 6 {
        // The last group reaches past the row's end, into the next row, which
        // always exists here. Those lanes are not used.
        for first in (6..pitch - 6).step_by(LANES) {
            let start = v * pitch + first;
            let (mr, mb) = (medians(cd_r, start, pitch), medians(cd_b, start, pitch));
            for lane in 0..LANES.min(pitch - 6 - first) {
                let i = start + lane;
                if data[i] == OUTSIDE
                    || data[i - pitch - 1] == OUTSIDE
                    || data[i - pitch + 1] == OUTSIDE
                    || data[i + pitch - 1] == OUTSIDE
                    || data[i + pitch + 1] == OUTSIDE
                {
                    continue;
                }
                fc_r[i] = mr[lane];
                fc_b[i] = mb[lane];
            }
        }
    }
    [fc_r, fc_b]
}

#[inline]
fn larger(a: f32, b: f32) -> f32 {
    if b > a {
        b
    } else {
        a
    }
}

/// Band-wide precomputed stride-2 chroma averages and pooled alternating-sign
/// Nyquist luma amplitude (#668). Cascading stride-4 onto `near` cancels both
/// 6 px and 12 px aliasing instead of leaking 6 px comb energy back in.
pub(in crate::render::demosaic) struct BandChroma {
    /// Stride-2 3×3 mean of `fc_r, fc_b` across `8..bh-8, 8..pitch-8`.
    pub(in crate::render::demosaic) near: [Vec<f32>; 2],
    /// Alternating-sign Nyquist green amplitude pooled over ±4 px (`9×9` mean).
    pub(in crate::render::demosaic) nyq: Vec<f32>,
}

impl BandChroma {
    pub(in crate::render::demosaic) fn build(
        green: &[f32],
        [fc_r, fc_b]: [&[f32]; 2],
        (pitch, bh): (usize, usize),
    ) -> Self {
        let len = bh * pitch;
        let mut near = [fc_r.to_vec(), fc_b.to_vec()];
        if bh > 16 && pitch > 16 {
            let w = pitch - 16;
            for (n, plane) in [fc_r, fc_b].into_iter().enumerate() {
                let mut row_tmp = vec![0.0f32; w];
                for v in 8..bh - 8 {
                    let start = v * pitch + 8;
                    average9(plane, (start, w, pitch), 2, &mut row_tmp);
                    near[n][start..start + w].copy_from_slice(&row_tmp);
                }
            }
        }
        let mut raw_nyq = vec![0.0f32; len];
        if bh > 12 && pitch > 12 {
            let w = pitch - 12;
            for v in 6..bh - 6 {
                let start = v * pitch + 6;
                let dst = &mut raw_nyq[start..start + w];
                for (s, scale) in [(1, 1.), (pitch, 1.), (pitch + 1, 0.85), (pitch - 1, 0.85)] {
                    let at = |from: usize| &green[from..from + w];
                    let (a, b, c) = (at(start - 2 * s), at(start - s), at(start));
                    let (d, e) = (at(start + s), at(start + 2 * s));
                    for (u, out) in dst.iter_mut().enumerate() {
                        let l0 = 2. * c[u] - b[u] - d[u];
                        let ll = 2. * b[u] - a[u] - c[u];
                        let lr = 2. * d[u] - c[u] - e[u];
                        if l0 * ll < 0. && l0 * lr < 0. {
                            let m = l0.abs().min(ll.abs()).min(lr.abs());
                            *out = larger(*out, scale * m);
                        }
                    }
                }
            }
        }
        // Pool raw_nyq over ±4 px (9×9 separable box mean) so envelope zeros
        // of T≈2.2 px feather barbs stay continuously detected (#668).
        let nyq = pool_band_box4(&raw_nyq, pitch, bh);
        Self { near, nyq }
    }
}

/// Fast separable radius-4 (`9×9`) box mean over `10..bh-10, 10..pitch-10`.
/// Sums each 9-tap window directly (no running sum) so cropped regions match
/// full-frame renders bit-for-bit without 1-ULP rounding drift.
fn pool_band_box4(src: &[f32], pitch: usize, bh: usize) -> Vec<f32> {
    let mut out = src.to_vec();
    if bh <= 20 || pitch <= 20 {
        return out;
    }
    let mut h_buf = vec![0.0f32; bh * pitch];
    let inv9 = 1.0f32 / 9.0;
    for v in 6..bh - 6 {
        let row = v * pitch;
        for u in 10..pitch - 10 {
            h_buf[row + u] = src[row + u - 4..row + u + 5].iter().sum::<f32>() * inv9;
        }
    }
    for v in 10..bh - 10 {
        let dst_row = v * pitch;
        for u in 10..pitch - 10 {
            let mut sum = 0.0f32;
            for dv in 0..9 {
                sum += h_buf[(v + dv - 4) * pitch + u];
            }
            out[dst_row + u] = sum * inv9;
        }
    }
    out
}

/// What the per-pixel steps need to know about one row, worked out in plain
/// loops over the whole row so that the compiler can use vector instructions.
#[derive(Default)]
pub(in crate::render::demosaic) struct RowChecks {
    /// Pooled alternating-sign 2 px green oscillation across H, V, diagonals.
    nyquist: Vec<f32>,
    /// Largest color step across 4 px, horizontally or vertically.
    color_step: Vec<f32>,
    /// Stride-2 mean (`near`) and cascaded stride-4-of-stride-2 mean (`wide`).
    near: [Vec<f32>; 2],
    wide: [Vec<f32>; 2],
    /// Largest color and green differences from the center, 6 px away.
    wide_color: Vec<f32>,
    wide_green: Vec<f32>,
    /// Whether the 3x3 block has a negative sample.
    pub(in crate::render::demosaic) negative: Vec<bool>,
}

impl RowChecks {
    /// Check the `width` pixels from `start`, which need 6 px around them.
    pub(in crate::render::demosaic) fn fill(
        &mut self,
        data: &[f32],
        green: &[f32],
        [fc_r, fc_b]: [&[f32]; 2],
        band: &BandChroma,
        (start, width, pitch): (usize, usize, usize),
    ) {
        self.nyquist.clear();
        self.nyquist
            .extend_from_slice(&band.nyq[start..start + width]);

        self.color_step.clear();
        self.color_step.resize(width, 0.);
        for s in [2, 2 * pitch] {
            for plane in [fc_r, fc_b] {
                let before = &plane[start - s..start - s + width];
                let after = &plane[start + s..start + s + width];
                for (u, out) in self.color_step.iter_mut().enumerate() {
                    *out = larger(*out, (before[u] - after[u]).abs());
                }
            }
        }
        for n in 0..2 {
            self.near[n].clear();
            self.near[n].extend_from_slice(&band.near[n][start..start + width]);
            // Cascade stride-4 onto stride-2 output (`±6` total support, zero 6px leak).
            average9(&band.near[n], (start, width, pitch), 4, &mut self.wide[n]);
        }
        for (planes, out) in [
            (&[fc_r, fc_b][..], &mut self.wide_color),
            (&[green][..], &mut self.wide_green),
        ] {
            out.clear();
            out.resize(width, 0.);
            for plane in planes {
                let center = &plane[start..start + width];
                for row in [start - 6 * pitch, start, start + 6 * pitch] {
                    for from in [row - 6, row, row + 6] {
                        let around = &plane[from..from + width];
                        for (u, out) in out.iter_mut().enumerate() {
                            *out = larger(*out, (around[u] - center[u]).abs());
                        }
                    }
                }
            }
        }
        self.negative.clear();
        self.negative.resize(width, false);
        for row in [start - pitch, start, start + pitch] {
            for from in row - 1..row + 2 {
                let samples = &data[from..from + width];
                for (u, out) in self.negative.iter_mut().enumerate() {
                    *out |= (samples[u] < 0.) & (samples[u] != OUTSIDE);
                }
            }
        }
    }
}

/// The mean of the 3x3 samples `s` px apart around each pixel of a row.
fn average9(
    plane: &[f32],
    (start, width, pitch): (usize, usize, usize),
    s: usize,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.resize(width, 0.);
    for row in [start - s * pitch, start, start + s * pitch] {
        let at = |from: usize| &plane[from..from + width];
        let (a, b, c) = (at(row - s), at(row), at(row + s));
        for (u, out) in out.iter_mut().enumerate() {
            *out += a[u] + b[u] + c[u];
        }
    }
    for out in out {
        *out *= 1. / 9.;
    }
}

/// Refine `(dr, db)` at interior pixel `i`: suppress periodic Nyquist moiré
/// across H, V, and diagonals, cascading stride-2 into stride-4 averages to
/// cancel 6–16 px beat waves without leaking 6 px comb energy (#660, #668).
#[allow(clippy::too_many_arguments)]
#[inline]
pub(in crate::render::demosaic) fn refine_pixel(
    data: &[f32],
    green: &[f32],
    fc_r: &[f32],
    fc_b: &[f32],
    i: usize,
    pitch: usize,
    (checks, u): (&RowChecks, usize),
) -> (f32, f32) {
    let p = pitch as isize;
    let (mut dr, mut db) = (fc_r[i], fc_b[i]);
    let g_ref = green[i].max(0.05);
    let (nyq, step_c) = (checks.nyquist[u], checks.color_step[u]);
    // Scale color-step ceiling with Nyquist luma amplitude so strong moiré
    // beats do not trip the macro color guard, while real edges (low nyq) stay
    // tightly protected (#668).
    let c_step_lo = 0.20 + 0.90 * nyq;
    let c_step_hi = 0.45 + 1.80 * nyq;
    if nyq <= 0.025 * g_ref || step_c >= c_step_hi {
        return (dr, db);
    }
    let valid_r = |rad: isize| {
        data[i.wrapping_add_signed(-rad * p - rad)] != OUTSIDE
            && data[i.wrapping_add_signed(-rad * p + rad)] != OUTSIDE
            && data[i.wrapping_add_signed(rad * p - rad)] != OUTSIDE
            && data[i.wrapping_add_signed(rad * p + rad)] != OUTSIDE
    };
    if valid_r(2) {
        let no_macro = 1. - super::super::smoothstep(c_step_lo, c_step_hi, step_c);
        let w = super::super::smoothstep(0.025 * g_ref, 0.12 * g_ref, nyq) * no_macro;
        if w > 0. {
            let (ar2, ab2) = (checks.near[0][u], checks.near[1][u]);
            let beat = super::super::smoothstep(0.04 * g_ref, 0.14 * g_ref, nyq) * no_macro;
            let (ar, ab) = if beat > 0. && valid_r(6) {
                let macro_c6 = larger(step_c, checks.wide_color[u]);
                let macro_g6 = checks.wide_green[u];
                let c6_lo = 0.12 + 0.85 * nyq;
                let c6_hi = 0.30 + 1.70 * nyq;
                let safe6 = (1. - super::super::smoothstep(c6_lo, c6_hi, macro_c6))
                    * (1. - super::super::smoothstep(0.35 * g_ref, 0.90 * g_ref, macro_g6));
                let beat_w = beat * safe6;
                if beat_w > 0. {
                    let (ar6, ab6) = (checks.wide[0][u], checks.wide[1][u]);
                    (ar2 + beat_w * (ar6 - ar2), ab2 + beat_w * (ab6 - ab2))
                } else {
                    (ar2, ab2)
                }
            } else {
                (ar2, ab2)
            };
            dr += w * (ar - dr);
            db += w * (ab - db);
        }
    }
    (dr, db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_medians_match_sorting() {
        let (pitch, bh) = (29, 16);
        let mut seed = 7u32;
        let mut noise = |n: usize| -> Vec<f32> {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 24) % 23) as f32 * 0.1 - 1.0
            };
            (0..n).map(|_| next()).collect()
        };
        let (r, b) = (noise(pitch * bh), noise(pitch * bh));
        let mut data = vec![0.3f32; pitch * bh];
        data[7 * pitch + 9] = OUTSIDE;
        let [fr, fb] = filter_color_diffs(&data, &r, &b, (pitch, bh));
        for v in 0..bh {
            for u in 0..pitch {
                let i = v * pitch + u;
                let inside = (6..bh - 6).contains(&v) && (6..pitch - 6).contains(&u);
                let near = |c: usize| {
                    c == OUTSIDE_AT
                        || CORNERS
                            .iter()
                            .any(|&d| c as isize + d == OUTSIDE_AT as isize)
                };
                const OUTSIDE_AT: usize = 7 * 29 + 9;
                const CORNERS: [isize; 4] = [-30, -28, 28, 30];
                for (buf, out) in [(&r, &fr), (&b, &fb)] {
                    let expected = if inside && !near(i) {
                        let mut all: Vec<f32> = (0..9)
                            .map(|n| buf[(v + n / 3 - 1) * pitch + u + n % 3 - 1])
                            .collect();
                        all.sort_by(f32::total_cmp);
                        all[4]
                    } else {
                        buf[i]
                    };
                    assert_eq!(out[i], expected, "at {u}, {v}");
                }
            }
        }
    }

    #[test]
    fn cascaded_nyquist_kills_6px_and_12px_beats_and_stops_at_macro_edge() {
        let (pitch, bh) = (40usize, 40usize);
        let n = pitch * bh;
        let data = vec![0.3f32; n];
        let mut green = vec![0.3f32; n];
        let mut fc_r_12 = vec![0.0f32; n];
        let mut fc_r_6 = vec![0.0f32; n];
        let fc_b = vec![0.0f32; n];
        for y in 0..bh {
            for x in 0..pitch {
                let k = y * pitch + x;
                green[k] = if (x + y) % 2 == 0 { 0.36 } else { 0.24 };
                fc_r_12[k] = 0.08 * ((x as f32) * std::f32::consts::TAU / 12.0).cos();
                fc_r_6[k] = 0.08 * ((x as f32) * std::f32::consts::TAU / 6.0).cos();
            }
        }
        let center = 20 * pitch + 20;
        let refine = |green: &[f32], fc_r: &[f32]| {
            let band = BandChroma::build(green, [fc_r, &fc_b], (pitch, bh));
            let mut checks = RowChecks::default();
            checks.fill(&data, green, [fc_r, &fc_b], &band, (center, 1, pitch));
            refine_pixel(&data, green, fc_r, &fc_b, center, pitch, (&checks, 0))
        };
        let (dr12, _) = refine(&green, &fc_r_12);
        assert!(
            dr12.abs() < 0.01,
            "cascaded stride-4 must cancel 12px beat wave: {dr12} vs {}",
            fc_r_12[center]
        );
        let (dr6, _) = refine(&green, &fc_r_6);
        assert!(
            dr6.abs() < 0.01,
            "cascaded filter must not leak 6px comb wave: {dr6} vs {}",
            fc_r_6[center]
        );
        // Macro luminance + color edge 6 px to the right: safe6 must block leak.
        let mut edge_g = green.clone();
        let mut edge_r = vec![0.0f32; n];
        for y in 0..bh {
            for x in 26..pitch {
                edge_g[y * pitch + x] = 0.85;
                edge_r[y * pitch + x] = 0.40;
            }
        }
        let (dr_edge, _) = refine(&edge_g, &edge_r);
        assert!(
            dr_edge.abs() < 1e-5,
            "safe6 must prevent macro edge leak, got {dr_edge}"
        );
    }
}
