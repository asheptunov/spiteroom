//! Embedded DNG 1.6 lens correction opcodes (`OpcodeList2` `FixVignetteRadial`
//! and `OpcodeList3` `WarpRectilinear`) applied in linear camera RGB (#633).
//!
//! Parsing is strictly bounds-checked and fail-safe: missing, unknown, or
//! malformed opcodes are ignored so decoding never fails on optional metadata.
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

const OP_WARP_RECTILINEAR: u32 = 1;
const OP_FIX_VIGNETTE_RADIAL: u32 = 3;
const MAX_OPCODES: u32 = 64;

/// Parsed DNG 1.6 geometric and radial-vignetting opcodes from the RAW IFD.
#[derive(Debug, Clone, PartialEq)]
pub struct DngLensOpcodes {
    /// ActiveArea `[left, top, width, height]` in sensor coordinates.
    pub active_area: [u32; 4],
    /// Optional `FixVignetteRadial` (opcode 3 from `OpcodeList2`).
    pub vignette: Option<FixVignetteRadial>,
    /// Optional `WarpRectilinear` (opcode 1 from `OpcodeList3`), 1 or 3 planes.
    pub warp: Option<WarpRectilinear>,
}

/// DNG 1.6 `FixVignetteRadial` (opcode 3): radial polynomial gain in linear RGB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixVignetteRadial {
    pub k: [f64; 5],
    pub center: [f64; 2],
}

/// Per-plane radial (`kr0..kr3`) and tangential (`kt0..kt1`) warp coefficients.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarpPlane {
    pub kr: [f64; 4],
    pub kt: [f64; 2],
}

/// DNG 1.6 `WarpRectilinear` (opcode 1): backward coordinate map per RGB plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarpRectilinear {
    pub planes: [WarpPlane; 3],
    pub center: [f64; 2],
}

fn read_u32_be(bytes: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(off..off.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn read_f64_be(bytes: &[u8], off: usize) -> Option<f64> {
    let v = f64::from_be_bytes(bytes.get(off..off.checked_add(8)?)?.try_into().ok()?);
    v.is_finite().then_some(v)
}

fn walk_opcodes<'a>(list: &'a [u8], mut visit: impl FnMut(u32, &'a [u8])) {
    let Some(count) = read_u32_be(list, 0).filter(|&n| n > 0 && n <= MAX_OPCODES) else {
        return;
    };
    let mut off = 4usize;
    for _ in 0..count {
        let (Some(id), Some(len), Some(start)) = (
            read_u32_be(list, off),
            read_u32_be(list, off + 12).map(|v| v as usize),
            off.checked_add(16),
        ) else {
            return;
        };
        let Some(payload) = start.checked_add(len).and_then(|end| list.get(start..end)) else {
            return;
        };
        visit(id, payload);
        off = start + len;
    }
}

/// Parse the first valid `FixVignetteRadial` (opcode 3) from `OpcodeList2`.
pub fn parse_opcode_list2(bytes: &[u8]) -> Option<FixVignetteRadial> {
    let mut found = None;
    walk_opcodes(bytes, |id, payload| {
        if found.is_none() && id == OP_FIX_VIGNETTE_RADIAL {
            found = parse_fix_vignette_radial(payload);
        }
    });
    found
}

/// Parse the first valid `WarpRectilinear` (opcode 1) from `OpcodeList3`.
pub fn parse_opcode_list3(bytes: &[u8]) -> Option<WarpRectilinear> {
    let mut found = None;
    walk_opcodes(bytes, |id, payload| {
        if found.is_none() && id == OP_WARP_RECTILINEAR {
            found = parse_warp_rectilinear(payload);
        }
    });
    found
}

fn parse_fix_vignette_radial(payload: &[u8]) -> Option<FixVignetteRadial> {
    if payload.len() != 56 {
        return None;
    }
    let mut k = [0.0f64; 5];
    for (i, slot) in k.iter_mut().enumerate() {
        *slot = read_f64_be(payload, i * 8)?;
    }
    let center = [read_f64_be(payload, 40)?, read_f64_be(payload, 48)?];
    if !center.iter().all(|c| (0.0..=1.0).contains(c)) {
        return None;
    }
    for step in 0..=8 {
        let r2 = step as f64 / 8.0;
        let g = 1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4]))));
        if !(0.1..=16.0).contains(&g) {
            return None;
        }
    }
    Some(FixVignetteRadial { k, center })
}

fn parse_warp_rectilinear(payload: &[u8]) -> Option<WarpRectilinear> {
    let planes = read_u32_be(payload, 0)? as usize;
    if planes != 1 && planes != 3 {
        return None;
    }
    let expected = 4 + (6 * planes + 2) * 8;
    if payload.len() != expected {
        return None;
    }
    let mut parsed = [WarpPlane {
        kr: [1.0, 0.0, 0.0, 0.0],
        kt: [0.0, 0.0],
    }; 3];
    for (p, dst) in parsed.iter_mut().take(planes).enumerate() {
        let base = 4 + p * 48;
        let kr = [
            read_f64_be(payload, base)?,
            read_f64_be(payload, base + 8)?,
            read_f64_be(payload, base + 16)?,
            read_f64_be(payload, base + 24)?,
        ];
        let kt = [
            read_f64_be(payload, base + 32)?,
            read_f64_be(payload, base + 40)?,
        ];
        // Guard against corrupt polynomials or radial fold-over.
        if !(0.5..=1.5).contains(&kr[0])
            || kr[1..].iter().any(|v| v.abs() > 0.5)
            || kt.iter().any(|v| v.abs() > 0.1)
        {
            return None;
        }
        let min_deriv = kr[0] + kr[1].min(0.0) * 3.0 + kr[2].min(0.0) * 5.0 + kr[3].min(0.0) * 7.0;
        if min_deriv <= 0.1 {
            return None;
        }
        *dst = WarpPlane { kr, kt };
    }
    if planes == 1 {
        parsed[1] = parsed[0];
        parsed[2] = parsed[0];
    }
    let c_off = 4 + planes * 48;
    let cx = read_f64_be(payload, c_off)?;
    let cy = read_f64_be(payload, c_off + 8)?;
    if !(0.25..=0.75).contains(&cx) || !(0.25..=0.75).contains(&cy) {
        return None;
    }
    Some(WarpRectilinear {
        planes: parsed,
        center: [cx, cy],
    })
}

#[inline]
fn active_geometry(active: [u32; 4], center: [f64; 2]) -> (f64, f64, f64) {
    let x0 = active[0] as f64;
    let y0 = active[1] as f64;
    let w = active[2].max(1) as f64;
    let h = active[3].max(1) as f64;
    let cx = x0 + center[0] * w;
    let cy = y0 + center[1] * h;
    let mx = (cx - x0).max(x0 + w - cx);
    let my = (cy - y0).max(y0 + h - cy);
    (cx, cy, mx.hypot(my).max(1.0))
}

impl DngLensOpcodes {
    /// Evaluate radial vignette gain at full-sensor pixel center `(sx, sy)`.
    #[inline]
    pub fn vignette_gain(&self, sx: f64, sy: f64) -> f32 {
        let Some(v) = self.vignette else {
            return 1.0;
        };
        let (cx, cy, m) = active_geometry(self.active_area, v.center);
        let r2 = (((sx - cx).powi(2) + (sy - cy).powi(2)) / (m * m)).clamp(0.0, 1.0);
        let k = v.k;
        let g = 1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4]))));
        (g as f32).clamp(0.1, 16.0)
    }

    /// Map destination full-sensor pixel center `(sx, sy)` to source pixel
    /// center `(ux, uy)` for plane `c` (`0 = R, 1 = G, 2 = B`).
    #[inline]
    pub fn warp_source(&self, sx: f64, sy: f64, c: usize) -> (f64, f64) {
        let Some(w) = self.warp else {
            return (sx, sy);
        };
        let (cx, cy, m) = active_geometry(self.active_area, w.center);
        let dx = (sx - cx) / m;
        let dy = (sy - cy) / m;
        let r2 = dx * dx + dy * dy;
        let p = w.planes[c];
        let f = p.kr[0] + r2 * (p.kr[1] + r2 * (p.kr[2] + r2 * p.kr[3]));
        let dx_t = p.kt[0] * (2.0 * dx * dy) + p.kt[1] * (r2 + 2.0 * dx * dx);
        let dy_t = p.kt[0] * (r2 + 2.0 * dy * dy) + p.kt[1] * (2.0 * dx * dy);
        (cx + m * (dx * f + dx_t), cy + m * (dy * f + dy_t))
    }

    /// Compute the source working-grid rectangle `(src_x0, src_y0, src_w, src_h)`
    /// in sensor coordinates (aligned to `ds` steps from `full_roi`) needed to
    /// bicubic-resample output `(x0, y0, out_w, out_h)` bit-identically to a
    /// full-frame render.
    pub(crate) fn source_bounds(
        &self,
        full_roi: (usize, usize, usize, usize),
        (x0, y0, out_w, out_h): (usize, usize, usize, usize),
        ds: usize,
    ) -> (usize, usize, usize, usize) {
        let (fx0, fy0, fw, fh) = full_roi;
        let full_out_w = (fw / ds).max(1);
        let full_out_h = (fh / ds).max(1);
        if self.warp.is_none()
            || (x0 == fx0 && y0 == fy0 && out_w == full_out_w && out_h == full_out_h)
        {
            return (x0, y0, out_w, out_h);
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        // Sample the perimeter of the output rectangle at fine intervals so
        // convex/concave radial arcs cannot bow outside the corner box.
        let half = 0.5 * ds as f64;
        let step_x = (out_w / 16).max(1);
        let step_y = (out_h / 16).max(1);
        let mut touch = |ox: usize, oy: usize| {
            let sx = x0 as f64 + ox as f64 * ds as f64 + half;
            let sy = y0 as f64 + oy as f64 * ds as f64 + half;
            for c in 0..3 {
                let (ux, uy) = self.warp_source(sx, sy, c);
                min_x = min_x.min(ux);
                min_y = min_y.min(uy);
                max_x = max_x.max(ux);
                max_y = max_y.max(uy);
            }
        };
        for ox in (0..out_w).step_by(step_x).chain(std::iter::once(out_w - 1)) {
            touch(ox, 0);
            touch(ox, out_h - 1);
        }
        for oy in (0..out_h).step_by(step_y).chain(std::iter::once(out_h - 1)) {
            touch(0, oy);
            touch(out_w - 1, oy);
        }
        // Convert sensor bounds to working-grid indices with 3-pixel Catmull-Rom
        // safety margin and clamp to `full_roi`. Near a corner the whole tile can
        // map outside the photo, where a full render repeats the edge pixels.
        let last_x = full_out_w.saturating_sub(1) as isize;
        let last_y = full_out_h.saturating_sub(1) as isize;
        let lo_ix = (((min_x - fx0 as f64) / ds as f64).floor() as isize - 3).clamp(0, last_x);
        let lo_iy = (((min_y - fy0 as f64) / ds as f64).floor() as isize - 3).clamp(0, last_y);
        let (lo_ix, lo_iy) = (lo_ix as usize, lo_iy as usize);
        let hi_ix =
            (((max_x - fx0 as f64) / ds as f64).ceil() as isize + 3).clamp(0, last_x) as usize;
        let hi_iy =
            (((max_y - fy0 as f64) / ds as f64).ceil() as isize + 3).clamp(0, last_y) as usize;
        (
            fx0 + lo_ix * ds,
            fy0 + lo_iy * ds,
            hi_ix.saturating_sub(lo_ix) + 1,
            hi_iy.saturating_sub(lo_iy) + 1,
        )
    }

    /// Apply `FixVignetteRadial` in-place on linear camera RGB pixels covering
    /// `(src_x0, src_y0, src_w, src_h)` at downsample `ds`.
    pub(crate) fn apply_vignette(
        &self,
        cam: &mut [[f32; 3]],
        (src_x0, src_y0, src_w): (usize, usize, usize),
        ds: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        if self.vignette.is_none() {
            return Some(());
        }
        let half = 0.5 * ds as f64;
        cam.par_chunks_mut(src_w)
            .enumerate()
            .try_for_each(|(oy, row)| {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                let sy = src_y0 as f64 + oy as f64 * ds as f64 + half;
                for (ox, px) in row.iter_mut().enumerate() {
                    let sx = src_x0 as f64 + ox as f64 * ds as f64 + half;
                    let g = self.vignette_gain(sx, sy);
                    px[0] *= g;
                    px[1] *= g;
                    px[2] *= g;
                }
                Some(())
            })
    }

    /// Resample `src` (covering `(src_x0, src_y0, src_w, src_h)` at downsample
    /// `ds`) into destination `(x0, y0, out_w, out_h)` via per-channel
    /// Catmull-Rom bicubic interpolation for `WarpRectilinear`.
    pub(crate) fn apply_warp(
        &self,
        src: &[[f32; 3]],
        (src_x0, src_y0, src_w, src_h): (usize, usize, usize, usize),
        (x0, y0, out_w, out_h): (usize, usize, usize, usize),
        ds: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<Vec<[f32; 3]>> {
        let mut out = vec![[0.0f32; 3]; out_w * out_h];
        let half = 0.5 * ds as f64;
        let ds_f = ds as f64;
        let max_u = (src_w.saturating_sub(1)) as f64;
        let max_v = (src_h.saturating_sub(1)) as f64;
        out.par_chunks_mut(out_w)
            .enumerate()
            .try_for_each(|(oy, row)| {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                let sy = y0 as f64 + oy as f64 * ds_f + half;
                for (ox, dst) in row.iter_mut().enumerate() {
                    let sx = x0 as f64 + ox as f64 * ds_f + half;
                    for (c, ch) in dst.iter_mut().enumerate() {
                        let (ux, uy) = self.warp_source(sx, sy, c);
                        let u = ((ux - src_x0 as f64) / ds_f - 0.5).clamp(0.0, max_u);
                        let v = ((uy - src_y0 as f64) / ds_f - 0.5).clamp(0.0, max_v);
                        *ch = sample_catmull_rom(src, src_w, src_h, u, v, c);
                    }
                }
                Some(())
            })?;
        Some(out)
    }
}

#[inline]
fn catmull_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t + t2 - 0.5 * t3,
        1.0 - 2.5 * t2 + 1.5 * t3,
        0.5 * t + 2.0 * t2 - 1.5 * t3,
        -0.5 * t2 + 0.5 * t3,
    ]
}

#[inline]
fn sample_catmull_rom(src: &[[f32; 3]], w: usize, h: usize, u: f64, v: f64, c: usize) -> f32 {
    let ix = u.floor() as isize;
    let iy = v.floor() as isize;
    let wx = catmull_weights((u - ix as f64) as f32);
    let wy = catmull_weights((v - iy as f64) as f32);
    let max_x = w.saturating_sub(1) as isize;
    let max_y = h.saturating_sub(1) as isize;
    let mut sum = 0.0f32;
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for (j, &ky) in wy.iter().enumerate() {
        let yy = (iy + j as isize - 1).clamp(0, max_y) as usize * w;
        let mut row_sum = 0.0f32;
        for (i, &kx) in wx.iter().enumerate() {
            let xx = (ix + i as isize - 1).clamp(0, max_x) as usize;
            let val = src[yy + xx][c];
            if (1..=2).contains(&i) && (1..=2).contains(&j) {
                lo = lo.min(val);
                hi = hi.max(val);
            }
            row_sum += kx * val;
        }
        sum += ky * row_sum;
    }
    // Clamp cubic overshoot to the immediate 2x2 bracket so sharp highlight or
    // shadow edges never ring or invert sign.
    sum.clamp(lo, hi)
}

#[cfg(test)]
#[path = "dng_opcodes_tests.rs"]
mod tests;
