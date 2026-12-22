//! V2 edge-aware CPU demosaic (#497). See docs/demosaic.md for methodology
//! and limitations. The native diagnostic entry point is independent of edits.

use super::{
    build_working, is_cancelled, roi, smoothstep, CpuRenderer, Frame, RenderParams, WorkingImage,
};
use crate::{CoreError, DecodedRaw, Result};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

mod flat;
mod selection;
pub use selection::supported;
pub(super) use selection::{guide_sampling, matching, reduce, GuideSampling, Head};

/// Build a trial head for [CpuRenderer::render_working]. Regions are sensor
/// coordinates relative to the usual pre-orientation render ROI. Crop edges
/// never act as image boundaries. Cancellation returns Ok(None).
pub fn working_image(
    cpu: &CpuRenderer,
    raw: &DecodedRaw,
    params: &RenderParams,
    cancel: Option<&AtomicBool>,
) -> Result<Option<WorkingImage>> {
    let invalid = |s: &str| CoreError::Decode(s.into());
    if params.downsample != 1 || params.region.is_some_and(|(_, _, w, h)| w == 0 || h == 0) {
        return Err(invalid(
            "edge-aware demosaic requires a nonempty 1:1 region",
        ));
    }
    let meta = &raw.metadata;
    if !meta.is_renderable()
        || raw.width.checked_mul(raw.height) != Some(raw.samples.len())
        || meta.black_levels.iter().any(|v| !v.is_finite())
        || [meta.crop_area, meta.active_area]
            .into_iter()
            .flatten()
            .any(|[x, y, w, h]| x.checked_add(w).is_none() || y.checked_add(h).is_none())
    {
        return Err(invalid("invalid sensor samples or metadata"));
    }
    let frame = Frame::new(raw);
    if !((meta.cfa_pattern.len() == 4 && frame.bayer) || x_trans(meta.cfa_pattern.as_bytes())) {
        return Err(invalid("expected Bayer or X-Trans mosaic"));
    }
    let (_, _, w, h) = roi(raw);
    if w < frame.cfa_w || h < frame.cfa_h {
        return Err(invalid("render area is smaller than one CFA repeat"));
    }
    Ok(build_working::<true>(
        raw,
        params,
        cancel,
        &cpu.calibration,
        GuideSampling::Legacy,
        &mut None,
    )
    .map(|mut head| {
        head.demosaic = Head::Probe;
        head
    }))
}

// Accept translated and reflected layouts in either orientation. Validate
// geometry before relying on two-pixel red and blue support at the corners.
fn x_trans(pattern: &[u8]) -> bool {
    const TILE: &[u8] = b"GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
    pattern.len() == 36
        && (0..36).any(|origin| {
            [false, true].into_iter().any(|swap| {
                pattern.iter().enumerate().all(|(i, &p)| {
                    let (x, y) = if swap { (i / 6, i % 6) } else { (i % 6, i / 6) };
                    TILE[((origin / 6 + y) % 6) * 6 + (origin + x) % 6] == p
                })
            })
        })
}

const BAND: usize = 32;
// Every finite sensor value, including -1, can be a real measurement.
const OUTSIDE: f32 = f32::NEG_INFINITY;
const RADIUS: isize = 4;
const PAD: usize = 2 + RADIUS as usize; // interpolation plus its green guide

struct Axis {
    step: isize,
    left: isize,
    right: isize,
    weight: f32,
    green_pairs: Vec<isize>,
}

struct Phase {
    own: usize,
    kernel: Option<flat::Kernel>,
    axes: Vec<Axis>,
    // Neighbors grouped by measured channel, with inverse squared distance.
    taps: [Vec<(isize, f32)>; 3],
}

impl Phase {
    fn new(frame: &Frame<'_>, phase: usize, pitch: isize) -> Self {
        let own = frame.cfa_plane[phase];
        let x = phase % frame.cfa_w + frame.cfa_w;
        let y = phase / frame.cfa_w + frame.cfa_h;
        let at = |dx, dy| frame.plane_at(x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
        let mut taps: [Vec<_>; 3] = Default::default();
        for dy in -2..=2 {
            for dx in -2..=2 {
                let dist = dx * dx + dy * dy;
                if dist > 0 {
                    taps[at(dx, dy)].push((dy * pitch + dx, 1. / dist as f32));
                }
            }
        }
        let mut axes = Vec::new();
        if own != 1 {
            for (dx, dy) in [(1isize, 0isize), (0, 1), (1, 1), (1, -1)] {
                let green = |sign| (1..=2).find(|&k| at(sign * k * dx, sign * k * dy) == 1);
                if let (Some(left), Some(right)) = (green(-1), green(1)) {
                    // X-Trans can straddle a thin line and still see two
                    // identical endpoints. Check adjacent parallel green
                    // differences across the surrounding 5x5 neighborhood.
                    let mut green_pairs = Vec::new();
                    if !frame.bayer {
                        for v in -2isize..=2 {
                            for u in -2isize..=2 {
                                if (u + dx).abs() <= 2
                                    && (v + dy).abs() <= 2
                                    && at(u, v) == 1
                                    && at(u + dx, v + dy) == 1
                                {
                                    green_pairs.push(v * pitch + u);
                                }
                            }
                        }
                    }
                    axes.push(Axis {
                        step: dy * pitch + dx,
                        left,
                        right,
                        weight: 1. / ((left + right) * (dx * dx + dy * dy)) as f32,
                        green_pairs,
                    });
                }
            }
        }
        Self {
            own,
            kernel: (!frame.bayer).then(|| flat::Kernel::new(pitch, at)),
            axes,
            taps,
        }
    }

    /// Interpolate on opposing green samples. At Bayer sites the two
    /// same-color samples at distance two supply a curvature correction.
    /// Prefer axes whose green endpoints and same-plane samples agree.
    fn green<const PERIOD: usize>(
        &self,
        data: &[f32],
        i: usize,
        local: flat::Estimate,
        gain: f32,
    ) -> f32 {
        if self.own == 1 {
            return data[i];
        }
        let at = |offset| data[i.wrapping_add_signed(offset)];
        let (mut sum, mut total) = (0., 0.);
        let mut quietest = f32::INFINITY;
        // Allow dark green measurements, but keep curvature correction
        // from inventing a darker undershoot alongside a bright edge.
        let mut floor = 0.0f32;
        for a in &self.axes {
            let (left, right) = (at(-a.left * a.step), at(a.right * a.step));
            if left == OUTSIDE || right == OUTSIDE {
                continue;
            }
            floor = floor.min(left).min(right);
            let mut value =
                (a.right as f32 * left + a.left as f32 * right) / (a.left + a.right) as f32;
            let mut gradient = (left - right).abs();
            if PERIOD == 2 {
                let (lo, hi) = (at(-2 * a.step), at(2 * a.step));
                if lo != OUTSIDE && hi != OUTSIDE {
                    let curvature = gain * (2. * data[i] - lo - hi);
                    gradient += curvature.abs();
                    value += 0.25 * curvature;
                }
            } else {
                let (mut slope, mut count) = (0., 0.);
                for &offset in &a.green_pairs {
                    let (l, r) = (at(offset), at(offset + a.step));
                    if l != OUTSIDE && r != OUTSIDE {
                        slope += (l - r).abs();
                        count += 1.;
                    }
                }
                if count > 0. {
                    gradient += 3. * slope / count;
                }
            }
            quietest = quietest.min(gradient);
            let w = a.weight / (0.01 + gradient).powi(2);
            sum += w * value;
            total += w;
        }
        if PERIOD != 2 && total > 0. {
            // At high frequencies a single pair can alias badly. Estimate
            // green from the measured channel and a smooth chroma field.
            let difference = local.mean[self.own] * gain - local.mean[1];
            let estimate = data[i] * gain - difference;
            let directional = sum / total;
            // A quiet direction alone also occurs on a flat noisy patch.
            // Require contrast across it before trusting that direction.
            let variation = (local.span[self.own] * gain).max(local.span[1]);
            let edge = smoothstep(0.04, 0.17, variation - 3. * quietest);
            return (estimate + edge * (directional - estimate)).max(floor);
        }
        if total == 0. {
            // True frame edge: no axis can be supported on both sides.
            for &(offset, w) in &self.taps[1] {
                let v = at(offset);
                if v != OUTSIDE {
                    floor = floor.min(v);
                    sum += w * v;
                    total += w;
                }
            }
        }
        (sum / total).max(floor)
    }

    /// Interpolate R-G and B-G in as-shot neutral units. Undo the gains
    /// immediately so an edit's actual white balance remains in the tail.
    fn rgb<const PERIOD: usize>(
        &self,
        data: &[f32],
        green: &[f32],
        i: usize,
        gains: [f32; 3],
    ) -> [f32; 3] {
        let mut result = [green[i]; 3];
        for c in [0, 2] {
            if self.own == c {
                result[c] = data[i];
                continue;
            }
            let (mut sum, mut total) = (0., 0.);
            let mut floor = 0.0f32;
            for &(offset, spatial) in &self.taps[c] {
                let j = i.wrapping_add_signed(offset);
                if data[j] == OUTSIDE {
                    continue;
                }
                if data[j] < floor {
                    floor = data[j];
                }
                let diff = (green[j] - green[i]).abs();
                let mut weight = spatial / (0.02 + diff);
                if PERIOD != 2 {
                    weight /= 1. + (diff / 0.14).powi(2);
                }
                sum += weight * (gains[c] * data[j] - green[j]);
                total += weight;
            }
            result[c] = ((green[i] + sum / total) / gains[c]).max(floor);
        }
        result
    }
}

// The tap offsets depend only on the row stride and sensor pattern.
// Fit rendering processes one short band at a time with the same stride.
fn phases(frame: &Frame<'_>, w: usize) -> Vec<Phase> {
    (0..frame.cfa_plane.len())
        .map(|p| Phase::new(frame, p, (w + 2 * PAD) as isize))
        .collect()
}

pub(super) fn fill(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    region: (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
) -> Option<()> {
    fill_with_phases(frame, raw, region, cam, cancel, &phases(frame, region.2))
}

fn fill_with_phases(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    region: (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
    phases: &[Phase],
) -> Option<()> {
    // Both supported tiles are square. Specialize the inner loops once
    // so phase arithmetic and the Bayer path need no dynamic division.
    if frame.bayer {
        fill_tiled::<2>(frame, raw, region, cam, cancel, phases)
    } else {
        fill_tiled::<6>(frame, raw, region, cam, cancel, phases)
    }
}

fn fill_tiled<const N: usize>(
    frame: &Frame<'_>,
    raw: &DecodedRaw,
    (x0, y0, w): (usize, usize, usize),
    cam: &mut [[f32; 3]],
    cancel: Option<&AtomicBool>,
    phases: &[Phase],
) -> Option<()> {
    let (rx, ry, rw, rh) = roi(raw);
    let wb = raw.metadata.wb_coeffs;
    let gain = |c: usize| {
        let g = wb[c] / wb[1];
        if g.is_finite() && g > 0. {
            g.clamp(0.1, 10.)
        } else {
            1.
        }
    };
    let gains = [gain(0), 1., gain(2)];
    let pitch = w + 2 * PAD;

    cam.par_chunks_mut(w * BAND)
        .enumerate()
        .try_for_each(|(band, rows)| {
            if is_cancelled(cancel) {
                return None;
            }
            let y0 = y0 + band * BAND;
            let h = rows.len() / w;
            // Anchor both passes to absolute CFA phase. The masked area beyond
            // the render rectangle must not contribute to black-level statistics.
            let mut data = vec![OUTSIDE; (h + 2 * PAD) * pitch];
            let mut green = vec![0.; data.len()];
            // Temporarily hold the flat/edge blend targets in the output.
            // Only one extra scalar per X-Trans pixel survives this pass.
            let phase = |x: usize, y: usize| y % N * N + x % N;
            let mut weights = (N != 2).then(|| vec![0.; rows.len()]);
            let x = |u: usize| (x0 + u).wrapping_sub(PAD);
            let y = |v: usize| (y0 + v).wrapping_sub(PAD);
            for v in 0..h + 2 * PAD {
                if !(ry..ry + rh).contains(&y(v)) {
                    continue;
                }
                for u in 0..pitch {
                    if (rx..rx + rw).contains(&x(u)) {
                        data[v * pitch + u] = frame.signed_at(x(u), y(v));
                    }
                }
            }
            for v in PAD - 2..h + PAD + 2 {
                for u in PAD - 2..pitch - PAD + 2 {
                    let i = v * pitch + u;
                    if data[i] != OUTSIDE {
                        let p = &phases[phase(x(u), y(v))];
                        let local = if N == 2 {
                            flat::Estimate::default()
                        } else {
                            p.kernel.as_ref()?.estimate(&data, i, p.own)
                        };
                        green[i] = p.green::<N>(&data, i, local, gains[p.own]);
                        if let (Some(buf), Some(kernel)) = (&mut weights, &p.kernel) {
                            if (PAD..PAD + w).contains(&u) && (PAD..PAD + h).contains(&v) {
                                let j = (v - PAD) * w + u - PAD;
                                (rows[j], buf[j]) =
                                    kernel.blend_target(&data, i, local, p.own, green[i]);
                            }
                        }
                    }
                }
            }
            for (v, row) in rows.chunks_mut(w).enumerate() {
                if is_cancelled(cancel) {
                    return None;
                }
                for (u, pixel) in row.iter_mut().enumerate() {
                    let i = (v + PAD) * pitch + u + PAD;
                    let phase = &phases[phase(x0 + u, y0 + v)];
                    let weight = weights.as_ref().map_or(0., |buf| buf[v * w + u]);
                    if weight == 1. {
                        continue;
                    }
                    let target = *pixel;
                    *pixel = phase.rgb::<N>(&data, &green, i, gains);
                    if weight > 0. {
                        for (out, mean) in pixel.iter_mut().zip(target) {
                            *out += weight * (mean - *out);
                        }
                    }
                }
            }
            Some(())
        })
}
