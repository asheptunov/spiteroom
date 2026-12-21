//! Transfer ratios from intact sensor blocks to clipped channels.
use super::super::smoothstep;
use super::{progressive, Block, Fix, Rgb, Sensor};

// Each ray contributes at most one independent color observation.
// Opposite directions cancel. Three adjacent rays (one side of a
// straight edge) have a mean unit vector of length about 0.8.
#[derive(Default)]
struct Support {
    directions: f32,
    axis: [f32; 2],
    distance: f32,
    area: f32,
}

impl Support {
    fn record(&mut self, dx: isize, dy: isize, distance: usize, quality: f32) {
        let unit = if dx != 0 && dy != 0 {
            std::f32::consts::FRAC_1_SQRT_2
        } else {
            1.
        };
        self.directions += quality;
        self.axis[0] += quality * unit * dx as f32;
        self.axis[1] += quality * unit * dy as f32;
        self.distance += quality * distance as f32;
    }

    fn confidence(&self) -> Option<f32> {
        let n = self.directions;
        if n <= 1. {
            return None;
        }
        // Two weak observations should not switch the entire block.
        // Give full weight to a majority of well-matched directions.
        let base = smoothstep(1., 5., n);
        let concentration = (self.axis[0].powi(2) + self.axis[1].powi(2)) / (n * n);
        let one_side = smoothstep(0.25, 0.64, concentration);
        // Coherent material next to an edge is useful up close. Fade
        // extrapolation to zero by six cells into the clipped region.
        let local = ((6. - self.distance / n) / 5.).clamp(0., 1.);
        let extended = base + (1. - base) * smoothstep(1., 3., self.area);
        let confidence = base + one_side * (extended * local - base);
        (confidence > 0.).then_some(confidence)
    }
}

impl Sensor<'_> {
    // Check the next cell on the same ray. This distinguishes continuous
    // color along a real edge from a few isolated chance matches.
    fn adjacent(&self, x: usize, y: usize, dx: isize, dy: isize, mean: Rgb) -> f32 {
        let (Some(i), Some(j)) = (
            x.checked_add_signed(dx * self.block as isize),
            y.checked_add_signed(dy * self.block as isize),
        ) else {
            return 0.;
        };
        if !self.contains(i, j) {
            return 0.;
        }
        let next = self.frame.demosaic_block(i, j, self.block);
        let delta = (0..3)
            .map(|c| (next[c] - mean[c]).abs())
            .fold(0f32, f32::max);
        1. - smoothstep(0.025, 0.08, delta)
    }

    pub(super) fn estimate(
        &self,
        x: usize,
        y: usize,
        source: Block,
        confidence: f32,
    ) -> Option<Fix> {
        let progressive = self.trigger < self.white;
        // At odd scales a valid donor can lie in the gap between doubling
        // distances. Include intermediate cells on the longer rays.
        let radii: &[usize] = if progressive {
            &[1, 2, 3, 4, 5, 6, 8, 12, 16]
        } else {
            &[1, 2, 4, 8, 16, 32]
        };
        let missing = |c: usize| source.clipped & (1 << c) != 0;
        let reference = (0..3)
            .filter(|&c| !missing(c))
            .max_by(|&a, &b| source.mean[a].total_cmp(&source.mean[b]))?;
        let level = source.mean[reference];
        if level < 0.05 {
            return None;
        }
        // Seek the nearest intact color on each ray. Ratios, never spatial
        // brightness, are transferred. Reject a different surviving hue or
        // a prediction inconsistent with the fact of sensor saturation.
        let mut weight = 0.;
        let mut reliability = 0.;
        let mut donors = 0;
        let mut support = Support::default();
        let mut sum = [0.; 3];
        let mut squares = [0.; 3];
        for (dx, dy) in [
            (0, -1),
            (1, -1),
            (1, 0),
            (1, 1),
            (0, 1),
            (-1, 1),
            (-1, 0),
            (-1, -1),
        ] {
            // Align probes with the same sampling grid, especially at odd
            // scales where straddling two blocks can mix unrelated colors.
            for &distance in radii {
                let step = (self.block * distance) as isize;
                if step > 96 {
                    break;
                }
                let (Some(i), Some(j)) = (
                    x.checked_add_signed(dx * step),
                    y.checked_add_signed(dy * step),
                ) else {
                    break;
                };
                if !self.contains(i, j) {
                    break;
                }
                if self.reaches(i, j, self.white) {
                    continue;
                }
                let donor = self.sample(i, j);
                // A near-white block may itself be on the plateau.
                let peak = donor.mean.into_iter().fold(0f32, f32::max);
                if !donor.clean {
                    continue;
                }
                let scale = level / donor.mean[reference];
                if !(1.0..=4.0).contains(&scale) {
                    break;
                }
                let predicted = donor.mean.map(|v| v * scale);
                let mut quality = 1f32;
                if !(0..3).all(|c| {
                    if missing(c) {
                        predicted[c] >= if progressive { 0.9 } else { 1. }
                    } else {
                        let residual = (predicted[c] - source.mean[c]).abs();
                        let tolerance = 0.015 + 0.08 * source.mean[c];
                        // Fade marginal matches before they fail the hue test.
                        if self.weighted_donors {
                            quality =
                                quality.min(1. - smoothstep(0.25 * tolerance, tolerance, residual));
                        }
                        residual <= tolerance
                    }
                }) {
                    break;
                }
                if self.weighted_donors {
                    quality *= 1. - smoothstep(5., 16., distance as f32);
                    support.record(dx, dy, distance, quality);
                    if distance <= 6 {
                        support.area += quality * self.adjacent(i, j, dx, dy, donor.mean);
                    }
                }
                let w = quality / distance as f32;
                for c in 0..3 {
                    sum[c] += predicted[c] * w;
                    squares[c] += predicted[c] * predicted[c] * w;
                }
                if progressive {
                    reliability += w * (1. - smoothstep(0.91, progressive::START, peak));
                }
                weight += w;
                donors += 1;
                break;
            }
        }
        if donors < 2 || (progressive && reliability == 0.) {
            return None;
        }
        let mut ratio = [0.; 3];
        let mut confidence = if progressive {
            confidence * reliability / weight
        } else {
            confidence
        };
        if self.weighted_donors {
            confidence *= support.confidence()?;
        }
        for c in 0..3 {
            if missing(c) {
                let mean = sum[c] / weight;
                // Conflicting evidence across an edge is not usable color.
                let variance = squares[c] / weight - mean * mean;
                if variance > (mean * 0.10).powi(2) {
                    return None;
                }
                ratio[c] = mean / level;
                // Taper confidence over the same 10% uncertainty allowed
                // across donors. Full support starts at sensor white.
                if self.weighted_donors {
                    confidence *=
                        1. - smoothstep((mean * 0.04).powi(2), (mean * 0.10).powi(2), variance);
                }
                if progressive {
                    confidence = confidence.min(smoothstep(0.90, 1., mean));
                }
            }
        }
        Some(Fix::Partial {
            reference,
            ratio,
            weight: confidence,
        })
    }
}
