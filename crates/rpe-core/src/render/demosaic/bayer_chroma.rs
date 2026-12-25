//! False-color median and radial Nyquist beat-moiré suppression for V2 Bayer
//! edge demosaic (#660).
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
pub(super) fn filter_color_diffs(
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

/// What the per-pixel steps need to know about one row, worked out in plain
/// loops over the whole row so that the compiler can use vector instructions.
#[derive(Default)]
pub(super) struct RowChecks {
    /// Strongest 2 px oscillation of green across H, V and both diagonals.
    nyquist: Vec<f32>,
    /// Largest color step across 4 px, horizontally or vertically.
    color_step: Vec<f32>,
    /// Averages of nine color differences 2 px and 6 px apart, as `[r, b]`.
    near: [Vec<f32>; 2],
    wide: [Vec<f32>; 2],
    /// Largest color and green differences from the center, 6 px away.
    wide_color: Vec<f32>,
    wide_green: Vec<f32>,
    /// Whether the 3x3 block has a negative sample.
    pub(super) negative: Vec<bool>,
}

impl RowChecks {
    /// Check the `width` pixels from `start`, which need 6 px around them.
    pub(super) fn fill(
        &mut self,
        data: &[f32],
        green: &[f32],
        [fc_r, fc_b]: [&[f32]; 2],
        (start, width, pitch): (usize, usize, usize),
    ) {
        self.nyquist.clear();
        self.nyquist.resize(width, 0.);
        for (s, scale) in [(1, 1.), (pitch, 1.), (pitch + 1, 0.85), (pitch - 1, 0.85)] {
            let at = |from: usize| &green[from..from + width];
            let (a, b, c) = (at(start - 2 * s), at(start - s), at(start));
            let (d, e) = (at(start + s), at(start + 2 * s));
            let smaller = |a: f32, b: f32| if b < a { b } else { a };
            for (u, out) in self.nyquist.iter_mut().enumerate() {
                let l0 = (2. * c[u] - b[u] - d[u]).abs();
                let ll = (2. * b[u] - a[u] - c[u]).abs();
                let lr = (2. * d[u] - c[u] - e[u]).abs();
                *out = larger(*out, scale * smaller(smaller(l0, ll), lr));
            }
        }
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
        for (n, plane) in [fc_r, fc_b].into_iter().enumerate() {
            average9(plane, (start, width, pitch), 2, &mut self.near[n]);
            average9(plane, (start, width, pitch), 6, &mut self.wide[n]);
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
/// across H, V, and diagonals, blending stride-2 with stride-6 averages to
/// cancel wider radial beat waves on fine repeating textures (#660). `checks`
/// holds this pixel at `u`.
#[allow(clippy::too_many_arguments)]
#[inline]
pub(super) fn refine_pixel(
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
    // Most pixels have no such pattern.
    if nyq <= 0.03 * g_ref || step_c >= 0.45 {
        return (dr, db);
    }
    let valid_r = |rad: isize| {
        data[i.wrapping_add_signed(-rad * p - rad)] != OUTSIDE
            && data[i.wrapping_add_signed(-rad * p + rad)] != OUTSIDE
            && data[i.wrapping_add_signed(rad * p - rad)] != OUTSIDE
            && data[i.wrapping_add_signed(rad * p + rad)] != OUTSIDE
    };
    if valid_r(2) {
        let no_macro = 1. - super::super::smoothstep(0.20, 0.45, step_c);
        let w = super::super::smoothstep(0.03 * g_ref, 0.14 * g_ref, nyq) * no_macro;
        if w > 0. {
            let (ar2, ab2) = (checks.near[0][u], checks.near[1][u]);
            let beat = super::super::smoothstep(0.05 * g_ref, 0.16 * g_ref, nyq) * no_macro;
            let (ar, ab) = if beat > 0. && valid_r(6) {
                // Only widen to stride-6 (13px) when there is no macro color or
                // luminance boundary within ±6 px so bright edges never leak into
                // adjacent dark skies (#660).
                let macro_c6 = larger(step_c, checks.wide_color[u]);
                let macro_g6 = checks.wide_green[u];
                let safe6 = (1. - super::super::smoothstep(0.12, 0.30, macro_c6))
                    * (1. - super::super::smoothstep(0.35 * g_ref, 0.90 * g_ref, macro_g6));
                let beat_w = beat * safe6;
                if beat_w > 0. {
                    let (ar6, ab6) = (checks.wide[0][u], checks.wide[1][u]);
                    (
                        ar2 + 0.80 * beat_w * (ar6 - ar2),
                        ab2 + 0.80 * beat_w * (ab6 - ab2),
                    )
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
                // Coarse steps, so that ties and negative values are common.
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
    fn row_checks_match_working_them_out_per_pixel() {
        let (pitch, start, width) = (40usize, 8 * 40 + 8, 23usize);
        let noise = |salt: usize| -> Vec<f32> {
            (0..pitch * 17)
                .map(|i| ((i * 7919 + salt * 104_729) % 257) as f32 / 257. - 0.1)
                .collect()
        };
        let (green, r, b) = (noise(1), noise(2), noise(3));
        let mut data = vec![0.3f32; pitch * 17];
        data[start + 5] = -0.02;
        data[start + 15] = OUTSIDE;
        let mut checks = RowChecks::default();
        // A second fill must not keep anything from the first.
        checks.fill(&data, &r, [&b, &green], (start + 1, width, pitch));
        checks.fill(&data, &green, [&r, &b], (start, width, pitch));
        for u in 0..width {
            let i = start + u;
            let alt = |s: usize| {
                let bend = |c: usize| (2. * green[c] - green[c - s] - green[c + s]).abs();
                bend(i).min(bend(i - s)).min(bend(i + s))
            };
            let nyquist = alt(1)
                .max(alt(pitch))
                .max(0.85 * alt(pitch + 1).max(alt(pitch - 1)));
            assert!((checks.nyquist[u] - nyquist).abs() < 1e-6, "at {u}");
            let around =
                |s: usize| (0..9).map(move |n| i + n / 3 * s * pitch + n % 3 * s - s * pitch - s);
            let largest =
                |buf: &[f32]| around(6).fold(0.0f32, |m, k| m.max((buf[k] - buf[i]).abs()));
            assert_eq!(checks.wide_color[u], largest(&r).max(largest(&b)));
            assert_eq!(checks.wide_green[u], largest(&green));
            for (n, buf) in [&r, &b].into_iter().enumerate() {
                for (s, stored) in [(2, &checks.near[n]), (6, &checks.wide[n])] {
                    let mean = around(s).map(|k| buf[k]).sum::<f32>() / 9.;
                    assert!((stored[u] - mean).abs() < 1e-6, "at {u}");
                }
            }
            let step = [2, 2 * pitch].into_iter().fold(0.0f32, |m, s| {
                m.max((r[i - s] - r[i + s]).abs())
                    .max((b[i - s] - b[i + s]).abs())
            });
            assert_eq!(checks.color_step[u], step);
            assert_eq!(checks.negative[u], (4..=6).contains(&u));
        }
    }

    #[test]
    fn stride6_nyquist_suppresses_diagonal_beat_wave_and_stops_at_macro_edge() {
        let pitch = 32usize;
        let bh = 32usize;
        let n = pitch * bh;
        let data = vec![0.3f32; n];
        // Diagonal 2px Nyquist oscillation in green + 12px false-color beat wave in fc_r.
        let mut green = vec![0.3f32; n];
        let mut fc_r = vec![0.0f32; n];
        let fc_b = vec![0.0f32; n];
        for y in 0..bh {
            for x in 0..pitch {
                let k = y * pitch + x;
                green[k] = if (x + y) % 2 == 0 { 0.36 } else { 0.24 };
                fc_r[k] = 0.04 * ((x as f32) * std::f32::consts::TAU / 12.0).cos();
            }
        }
        let center = 16 * pitch + 16;
        let refine = |green: &[f32], fc_r: &[f32]| {
            let mut checks = RowChecks::default();
            checks.fill(&data, green, [fc_r, &fc_b], (center, 1, pitch));
            refine_pixel(&data, green, fc_r, &fc_b, center, pitch, (&checks, 0))
        };
        let (dr, _) = refine(&green, &fc_r);
        assert!(
            dr.abs() < fc_r[center].abs() * 0.45,
            "stride-6 beat filter should damp 12px Nyquist wave: {dr} vs {}",
            fc_r[center]
        );
        // Place a bright colored macro edge 6 px to the right: safe6 must block stride-6 leak.
        let mut edge_g = green.clone();
        let mut edge_r = vec![0.0f32; n];
        for y in 0..bh {
            for x in 22..pitch {
                edge_g[y * pitch + x] = 0.85;
                edge_r[y * pitch + x] = 0.40;
            }
        }
        let (dr_edge, _) = refine(&edge_g, &edge_r);
        assert!(
            dr_edge.abs() < 1e-5,
            "safe6 must prevent stride-6 macro edge leak, got {dr_edge}"
        );
    }
}
