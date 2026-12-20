//! Opt-in reconstruction of physically saturated sensor channels (#493).
//! Detection uses CFA samples, independent of display clipping and edits.
//! Build once for a cached head. Apply after NR, before exposure and WB.

use super::{is_cancelled, roi, AtomicBool, DecodedRaw, Frame, WorkingImage};
use rayon::prelude::*;

#[path = "progressive.rs"]
mod progressive;

type Rgb = [f32; 3];

/// Number of **sensor blocks**, not pixels. At 1:1 one block spans a CFA
/// period. Each preview sample represents one block at coarser scales.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub one: usize,
    pub two: usize,
    pub all: usize,
    pub recovered_partial: usize,
}

/// Sparse per-head map. Adjacent fully clipped blocks share a constant run.
/// A region reads its evidence directly from the full sensor and needs no
/// extra halo in the demosaiced buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    rows: Vec<Vec<Run>>,
    offset: (usize, usize),
    step: usize,
    counts: Counts,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    start: usize,
    end: usize,
    fix: Fix,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fix {
    Neutral(Rgb),
    Boundary {
        target: Rgb,
        weight: f32,
    },
    // Zero ratios mark measured channels that must remain untouched.
    Partial {
        reference: usize,
        ratio: Rgb,
        weight: f32,
    },
}

struct Block {
    mean: Rgb,
    clipped: u8,
    clean: bool,
}

struct Sensor<'a> {
    frame: Frame<'a>,
    white: u16,
    trigger: u16,
    bounds: (usize, usize, usize, usize),
    block: usize,
    neutral: Rgb,
}

impl Sensor<'_> {
    fn contains(&self, x: usize, y: usize) -> bool {
        let (left, top, right, bottom) = self.bounds;
        x >= left && y >= top && x + self.block <= right && y + self.block <= bottom
    }

    // Most blocks are not clipped. Avoid demosaicing them a second time.
    fn reaches(&self, x: usize, y: usize, threshold: u16) -> bool {
        (y..y + self.block).any(|row| {
            let start = row * self.frame.width + x;
            self.frame.samples[start..start + self.block]
                .iter()
                .any(|&v| v >= threshold)
        })
    }

    fn sample(&self, x: usize, y: usize) -> Block {
        let mut mean = [0.; 3];
        let mut count = [0; 3];
        let mut clipped = 0b111;
        let mut clean = true;
        for j in y..y + self.block {
            for i in x..x + self.block {
                let c = self.frame.plane_at(i, j);
                let value = self.frame.norm_at(i, j);
                mean[c] += value;
                count[c] += 1;
                if self.frame.samples[j * self.frame.width + i] < self.white {
                    clipped &= !(1 << c);
                }
                clean &= value < 0.995;
            }
        }
        for c in 0..3 {
            mean[c] /= count[c].max(1) as f32;
        }
        // Never infer saturation from a missing or partially sampled color.
        if count.contains(&0) {
            clipped = 0;
            clean = false;
        }
        Block {
            mean,
            clipped,
            clean,
        }
    }

    fn repair(&self, x: usize, y: usize, counts: &mut Counts) -> Option<Fix> {
        if !self.contains(x, y) || !self.reaches(x, y, self.trigger) {
            return None;
        }
        let mut source = self.sample(x, y);
        let confidence = if self.trigger < self.white && source.clipped != 0b111 {
            progressive::support(&mut source)?
        } else {
            1.
        };
        match source.clipped.count_ones() {
            0 => return None,
            1 => counts.one += 1,
            2 => counts.two += 1,
            _ => {
                counts.all += 1;
                // There is no texture evidence. A constant as-shot neutral
                // prevents a false WB hue when darkening a blown-out area.
                return Some(Fix::Neutral(self.neutral));
            }
        }
        let fix = self.estimate(x, y, source, confidence)?;
        counts.recovered_partial += 1;
        Some(fix)
    }

    fn estimate(&self, x: usize, y: usize, source: Block, confidence: f32) -> Option<Fix> {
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
        let mut donors = 0;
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
            for distance in [1, 2, 4, 8, 16, 32] {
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
                if !donor.clean {
                    continue;
                }
                let scale = level / donor.mean[reference];
                if !(1.0..=4.0).contains(&scale) {
                    break;
                }
                let predicted = donor.mean.map(|v| v * scale);
                if !(0..3).all(|c| {
                    if missing(c) {
                        predicted[c] >= 1.
                    } else {
                        (predicted[c] - source.mean[c]).abs() <= 0.015 + 0.08 * source.mean[c]
                    }
                }) {
                    break;
                }
                let w = 1. / distance as f32;
                for c in 0..3 {
                    sum[c] += predicted[c] * w;
                    squares[c] += predicted[c] * predicted[c] * w;
                }
                weight += w;
                donors += 1;
                break;
            }
        }
        if donors < 2 {
            return None;
        }
        let mut ratio = [0.; 3];
        for c in 0..3 {
            if missing(c) {
                let mean = sum[c] / weight;
                // Conflicting evidence across an edge is not usable color.
                if squares[c] / weight - mean * mean > (mean * 0.10).powi(2) {
                    return None;
                }
                ratio[c] = mean / level;
            }
        }
        Some(Fix::Partial {
            reference,
            ratio,
            weight: confidence,
        })
    }
}

pub(super) fn as_shot_wb(raw: &DecodedRaw) -> Rgb {
    let coeffs = raw.metadata.wb_coeffs;
    [coeffs[0], coeffs[1], coeffs[2]].map(|v| {
        if v.is_finite() && v > 0. {
            v.clamp(0.1, 10.)
        } else {
            1.
        }
    })
}

impl Plan {
    /// Build using the same RAW as the working head. Cancellation discards
    /// the incomplete map. This never modifies the original samples or head.
    pub fn build(
        head: &WorkingImage,
        raw: &DecodedRaw,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        Self::build_for_tone(head, raw, true, false, cancel)
    }

    pub(super) fn build_for_tone(
        head: &WorkingImage,
        raw: &DecodedRaw,
        cover_edges: bool,
        progressive: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        if is_cancelled(cancel) {
            return None;
        }
        let frame = Frame::new(raw);
        let ds = head.downsample;
        let block = ds.max(frame.cfa_period());
        let step = if ds == 1 { block } else { 1 };
        let (left, top, w, h) = roi(raw);
        // The last CFA cell may straddle the active area. For new edits,
        // slide its evidence window inward to the last complete cell. Keep
        // the output grid fixed and never borrow masked sensor margins.
        // Sensor::contains still rejects an active area smaller than a cell.
        let origin = |pos: usize, size: usize| {
            if cover_edges {
                pos.min(size.saturating_sub(block))
            } else {
                pos
            }
        };
        let wb = as_shot_wb(raw);
        let peak = wb[0].max(wb[1]).max(wb[2]);
        let white = raw.metadata.white_level.clamp(1, u16::MAX.into()) as u16;
        let sensor = Sensor {
            frame,
            white,
            trigger: if progressive {
                (progressive::START * white as f32) as u16
            } else {
                white
            },
            bounds: (left, top, left + w, top + h),
            block,
            neutral: wb.map(|v| peak / v),
        };
        let x0 = (head.origin.0 * ds as f32).round() as usize;
        let y0 = (head.origin.1 * ds as f32).round() as usize;
        let offset = (x0 % step, y0 % step);
        let columns = (head.width + offset.0).div_ceil(step);
        let height = (head.height + offset.1).div_ceil(step);
        let mut rows = vec![Vec::<Run>::new(); height];
        let counts = rows
            .par_iter_mut()
            .enumerate()
            .map(|(j, row)| {
                let mut counts = Counts::default();
                let y = top + origin(y0 - offset.1 + j * step * ds, h);
                for i in 0..columns {
                    if i % 128 == 0 && is_cancelled(cancel) {
                        return None;
                    }
                    let x = left + origin(x0 - offset.0 + i * step * ds, w);
                    if let Some(fix) = sensor
                        .repair(x, y, &mut counts)
                        .or_else(|| progressive.then(|| sensor.edge_estimate(x, y)).flatten())
                    {
                        if let Some(last) = row.last_mut().filter(|r| r.end == i && r.fix == fix) {
                            last.end += 1;
                        } else {
                            row.push(Run {
                                start: i,
                                end: i + 1,
                                fix,
                            });
                        }
                    }
                }
                Some(counts)
            })
            .try_reduce(Counts::default, |a, b| {
                Some(Counts {
                    one: a.one + b.one,
                    two: a.two + b.two,
                    all: a.all + b.all,
                    recovered_partial: a.recovered_partial + b.recovered_partial,
                })
            })?;
        Some(Self {
            rows,
            offset,
            step,
            counts,
        })
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Coordinates are local to the working head used to build this plan.
    #[inline]
    pub fn apply(&self, x: usize, y: usize, camera: Rgb) -> Rgb {
        self.apply_with_evidence(x, y, camera, None)
    }

    pub(super) fn apply_with_evidence(
        &self,
        x: usize,
        y: usize,
        camera: Rgb,
        evidence: Option<(Rgb, Rgb)>,
    ) -> Rgb {
        let fallback = || {
            evidence.map_or(camera, |(wb, shoulder)| {
                progressive::recover(camera, wb, shoulder)
            })
        };
        let row = &self.rows[(y + self.offset.1) / self.step];
        if row.is_empty() {
            return fallback();
        }
        let column = (x + self.offset.0) / self.step;
        let index = row.partition_point(|r| r.end <= column);
        let Some(run) = row.get(index).filter(|r| r.start <= column) else {
            return fallback();
        };
        run.fix.apply(camera, evidence.is_some(), fallback)
    }

    /// For offline comparisons on a private copy. Use Color and Luminance
    /// zero so subsequent NR cannot alter the reconstructed channel ratios.
    pub fn apply_to(&self, head: &mut WorkingImage) {
        head.preview_filter = Default::default();
        head.cam
            .par_chunks_mut(head.width)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, camera) in row.iter_mut().enumerate() {
                    *camera = self.apply(x, y, *camera);
                }
            });
    }
}
