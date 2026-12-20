//! X-Trans local statistics. A flat reconstruction is appropriate only when
//! the mosaic has little same-plane contrast and no coherent green texture.

use super::smoothstep;

#[derive(Default)]
pub(super) struct Kernel {
    planes: [Vec<(isize, f32)>; 3],
    weights: [f32; 3],
    corner: usize,
    adjacent: Vec<(isize, isize)>,
    lines: [[Vec<isize>; 2]; 2],
}

#[derive(Clone, Copy, Default)]
pub(super) struct Estimate {
    pub mean: [f32; 3],
    pub span: [f32; 3],
    pub flat: f32,
}

impl Kernel {
    pub fn new(pitch: isize, at: impl Fn(isize, isize) -> usize) -> Self {
        let r = super::RADIUS;
        let mut result = Self {
            corner: (r * (pitch + 1)) as usize,
            ..Self::default()
        };
        let tent = |d: isize| (r + 1 - d.abs()) as f32;
        for y in -r..=r {
            for x in -r..=r {
                let color = at(x, y);
                let offset = y * pitch + x;
                let weight = tent(x) * tent(y);
                result.planes[color].push((offset, weight));
                result.weights[color] += weight;
                if color != 1 {
                    if y == 0 {
                        result.lines[0][color / 2].push(offset);
                    }
                    if x == 0 {
                        result.lines[1][color / 2].push(offset);
                    }
                }
                if color == 1 {
                    if x < r && at(x + 1, y) == 1 {
                        result.adjacent.push((offset, offset + 1));
                    }
                    if y < r && at(x, y + 1) == 1 {
                        result.adjacent.push((offset, offset + pitch));
                    }
                }
            }
        }
        result
    }

    pub fn estimate(&self, data: &[f32], i: usize, own: usize) -> Estimate {
        // The active sensor area is a rectangle. Two opposite corners
        // inside it guarantee that every tap is present, even in the
        // halo of a requested crop. Keep summation order identical.
        if data[i - self.corner] != super::OUTSIDE && data[i + self.corner] != super::OUTSIDE {
            self.measure::<true>(data, i, own)
        } else {
            self.measure::<false>(data, i, own)
        }
    }

    fn measure<const FULL: bool>(&self, data: &[f32], i: usize, own: usize) -> Estimate {
        let at = |offset| data[i.wrapping_add_signed(offset)];
        let mut estimate = Estimate::default();
        let mut var = [0.0f32; 3];
        // A high-contrast green patch needs neither the noise average nor
        // the equal-green edge check. On such patches only the guide's own
        // color and green means are needed.
        for c in [1, 0, 2] {
            if var[1] >= 0.045 * 0.045 && estimate.span[1] >= 0.25 && c != own {
                continue;
            }
            let plane = &self.planes[c];
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut weight, mut sum, mut square) = (0., 0., 0.);
            for &(offset, w) in plane {
                let value = at(offset);
                if FULL || value != super::OUTSIDE {
                    sum += w * value;
                    square += w * value * value;
                    if !FULL {
                        weight += w;
                    }
                    if value < lo {
                        lo = value;
                    }
                    if value > hi {
                        hi = value;
                    }
                }
            }
            if FULL {
                weight = self.weights[c];
            }
            let m = sum / weight;
            estimate.mean[c] = m;
            estimate.span[c] = hi - lo;
            var[c] = (square / weight - m * m).max(0.);
        }
        let deviation = var[0].max(var[1]).max(var[2]).sqrt();
        if deviation >= 0.045 {
            return estimate;
        }

        // Independent noise gives E[(a-b)^2] = 2*variance. A low ratio
        // indicates structure even where the overall contrast is modest.
        let (mut energy, mut count) = (0., 0.);
        for &(a, b) in &self.adjacent {
            let (u, v) = (at(a), at(b));
            if FULL || (u != super::OUTSIDE && v != super::OUTSIDE) {
                energy += (u - v).powi(2);
                if !FULL {
                    count += 1.;
                }
            }
        }
        if FULL {
            count = self.adjacent.len() as f32;
        }
        let ratio = (energy + 1e-6) / (2. * count * var[1] + 1e-6);
        estimate.flat = (1. - smoothstep(0.023, 0.045, deviation)) * smoothstep(0.24, 0.64, ratio);
        estimate
    }

    /// If the transition is all in red or blue, green can't tell us which
    /// side of the edge a neighbor is on. X-Trans has both red and blue
    /// samples on every row and column. Follow the quieter line only when
    /// there is clear evidence for one axis, and never replace the measured
    /// site with an interpolated one on these edges.
    pub fn blend_target(
        &self,
        data: &[f32],
        i: usize,
        local: Estimate,
        own: usize,
        green: f32,
    ) -> ([f32; 3], f32) {
        let contrast = local.span[0].max(local.span[2]);
        if contrast < 0.10 || local.span[1] >= 0.25 || local.span[1] >= 0.25 * contrast {
            return (local.mean, local.flat);
        }
        let mut means = [[0.; 2]; 2];
        let mut span = [0.0f32; 2];
        for (axis, lines) in self.lines.iter().enumerate() {
            for (channel, line) in lines.iter().enumerate() {
                let (mut lo, mut hi, mut count) = (f32::INFINITY, f32::NEG_INFINITY, 0.);
                for &offset in line {
                    let v = data[i.wrapping_add_signed(offset)];
                    if v != super::OUTSIDE {
                        means[axis][channel] += v;
                        count += 1.;
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                if count < 1. {
                    return (local.mean, local.flat);
                }
                means[axis][channel] /= count;
                span[axis] = span[axis].max(hi - lo);
            }
        }
        let axis = usize::from(span[1] < span[0]);
        let weight = smoothstep(0.10, 0.25, span[1 - axis] - 3. * span[axis])
            * (1. - smoothstep(0.06, 0.25, local.span[1] / contrast));
        if weight == 0. {
            return (local.mean, local.flat);
        }
        let mut target = [means[axis][0], green, means[axis][1]];
        target[own] = data[i];
        (target, weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interior_statistics_match_the_boundary_path_bit_for_bit() {
        let cfa = b"GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
        let radius = super::super::RADIUS;
        let pitch = 2 * radius + 1;
        let center = (pitch * pitch / 2) as usize;
        for phase in 0..36 {
            let at = |dx: isize, dy: isize| {
                let x = (phase % 6 + dx).rem_euclid(6);
                let y = (phase / 6 + dy).rem_euclid(6);
                match cfa[(6 * y + x) as usize] {
                    b'R' => 0,
                    b'G' => 1,
                    _ => 2,
                }
            };
            let kernel = Kernel::new(pitch, at);
            let own = at(0, 0);
            let bits = |e: Estimate| {
                (
                    e.mean.map(f32::to_bits),
                    e.span.map(f32::to_bits),
                    e.flat.to_bits(),
                )
            };
            for amplitude in [0., 0.006, 0.04, 0.3] {
                let mut data: Vec<_> = (0..pitch * pitch)
                    .map(|i| {
                        let u = ((i * 29 + i * i * 17) % 103) as f32 / 51. - 1.;
                        0.002 + u * amplitude
                    })
                    .collect();
                for edge in [false, true] {
                    if edge {
                        data[..pitch as usize].fill(super::super::OUTSIDE);
                    }
                    assert_eq!(
                        bits(kernel.estimate(&data, center, own)),
                        bits(kernel.measure::<false>(&data, center, own))
                    );
                }
            }
        }
    }
}
