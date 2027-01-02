//! Brush stamping and first-point Auto Mask references.
use super::*;
use std::collections::BTreeSet;

/// Auto Mask tolerance band, as a fraction of the display cube's diagonal.
/// Inside `INNER` a stamp paints at full strength; past `OUTER` it paints
/// nothing; between, it rolls off with the same `smoothstep` the brush feather
/// uses, so an auto-masked edge reads as soft as a feathered one.
pub(super) const AUTO_MASK_INNER: f32 = 0.10;
const AUTO_MASK_OUTER: f32 = 0.25;
/// 1/√3 — normalizes the RGB distance so a black-vs-white edge reads exactly 1.
const INV_SQRT3: f32 = 0.577_350_3;

/// Stamp positions along a stroke's polyline: the first point, then stamps
/// every `spacing` of arc length (pressure interpolated per stamp), carrying
/// the residual across segments so spacing stays uniform through corners.
fn stroke_stamps(points: &[(f32, f32, f32)], spacing: f32) -> Vec<(f32, f32, f32)> {
    let mut stamps = vec![points[0]];
    let mut carry = 0.0f32;
    for w in points.windows(2) {
        let ((ax, ay, ap), (bx, by, bp)) = (w[0], w[1]);
        let seg = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        if seg <= 0.0 {
            continue;
        }
        let mut d = spacing - carry;
        while d <= seg {
            let t = d / seg;
            stamps.push((ax + (bx - ax) * t, ay + (by - ay) * t, ap + (bp - ap) * t));
            d += spacing;
        }
        carry = seg - (d - spacing);
    }
    stamps
}

/// Auto Mask's per-pixel gate: 1 where the pixel matches the stamp's
/// reference color, rolling to 0 across the tolerance band.
pub(super) fn auto_mask_weight(pixel: [f32; 3], reference: [f32; 3]) -> f32 {
    let d = ((pixel[0] - reference[0]).powi(2)
        + (pixel[1] - reference[1]).powi(2)
        + (pixel[2] - reference[2]).powi(2))
    .sqrt()
        * INV_SQRT3;
    if d <= AUTO_MASK_INNER {
        1.0
    } else if d >= AUTO_MASK_OUTER {
        0.0
    } else {
        1.0 - smoothstep(AUTO_MASK_INNER, AUTO_MASK_OUTER, d)
    }
}

/// The pre-local display pixel under a whole-frame working position, or
/// `None` when this buffer does not hold it; legacy direct region renders
/// can then fall back to the current stamp's local sample.
///
/// A stroke may legitimately spill past the frame edge — the GUI does not clamp
/// paint positions (`img_uv`), so dragging the brush off the photo records
/// stamp centers outside `[0, full)` — while the stamp's radius still reaches
/// back into the image. Those off-canvas centers clamp to the nearest
/// whole-frame pixel, whose color is the right reference for the part of the
/// stamp that does land on the photo; without this, an edge-of-frame stroke
/// would silently paint ungated. A center that is *inside* the frame but
/// outside this buffer is the region-render case instead: those pixels
/// genuinely aren't here, so the legacy caller uses a local stamp sample.
fn sample_at(disp: &[[f32; 3]], frame: &CoverageFrame, wx: f32, wy: f32) -> Option<[f32; 3]> {
    debug_assert!(
        matches!(frame.space, FrameSpace::Working),
        "pixel sampling is only defined in working space (#270)"
    );
    let (cx, cy) = clamp_sample(frame, wx, wy);
    let bx = (cx - frame.origin.0).floor();
    let by = (cy - frame.origin.1).floor();
    if bx < 0.0 || by < 0.0 {
        return None;
    }
    let (bx, by) = (bx as usize, by as usize);
    (bx < frame.buf_w && by < frame.buf_h).then(|| disp[by * frame.buf_w + bx])
}

fn clamp_sample(frame: &CoverageFrame, wx: f32, wy: f32) -> (f32, f32) {
    (
        wx.clamp(0.0, (frame.full_w as f32 - 1.0).max(0.0)),
        wy.clamp(0.0, (frame.full_h as f32 - 1.0).max(0.0)),
    )
}

fn reference_point(frame: &CoverageFrame, wx: f32, wy: f32) -> (usize, usize) {
    let (x, y) = clamp_sample(frame, wx, wy);
    (x.floor() as usize, y.floor() as usize)
}

pub(crate) fn reference_points(
    mask: &Mask,
    frame: &CoverageFrame,
    points: &mut BTreeSet<(usize, usize)>,
) {
    for component in &mask.components {
        let MaskGeometry::Brush { strokes } = &component.geometry else {
            continue;
        };
        let frame = frame.with_anchor(component.anchor.unwrap_or(frame.crop));
        for stroke in strokes.iter().filter(|stroke| stroke.auto_mask) {
            if let Some(first) = stroke.points.first() {
                let (x, y) = frame.to_frame(first.pos[0], first.pos[1]);
                points.insert(reference_point(&frame, x, y));
            }
        }
    }
}

/// Accumulate one stroke onto the mask: stamp soft discs along the polyline
/// into a bbox-bounded scratch (so `flow` accumulates and `density` clamps
/// per stroke), then add — or for `erase`, subtract — the stroke onto `cov`.
/// `disp` is the render's pre-local display-referred buffer; when the stroke
/// has `auto_mask` set, each stamp's deposit is additionally gated by how
/// close the pixel under it is to the sample under the stroke's first point
/// (see the module docs).
pub(super) fn stamp_stroke(
    cov: &mut [f32],
    stroke: &BrushStroke,
    frame: &CoverageFrame,
    pixels: Option<MaskPixels<'_>>,
) {
    let r = frame.radius(stroke.size);
    if stroke.points.is_empty() || r <= 0.0 {
        return;
    }
    let pts: Vec<(f32, f32, f32)> = stroke
        .points
        .iter()
        .map(|p| {
            let (x, y) = frame.to_frame(p.pos[0], p.pos[1]);
            (x, y, p.pressure.clamp(0.0, 1.0))
        })
        .collect();
    // Quarter-radius stamp spacing: dense enough that overlapping stamps read
    // as one continuous line. Radius-relative, so placement (and therefore
    // coverage) is resolution-independent; the small floor only bounds work
    // for sub-pixel radii.
    let stamps = stroke_stamps(&pts, (r * 0.25).max(0.25));

    // Stroke bbox in buffer pixel indices, clamped to the buffer.
    let inv = |v: f32, o: f32| v - o;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(sx, sy, _) in &stamps {
        x0 = x0.min(inv(sx, frame.origin.0) - r);
        y0 = y0.min(inv(sy, frame.origin.1) - r);
        x1 = x1.max(inv(sx, frame.origin.0) + r);
        y1 = y1.max(inv(sy, frame.origin.1) + r);
    }
    let bx0 = (x0.floor().max(0.0)) as usize;
    let by0 = (y0.floor().max(0.0)) as usize;
    let bx1 = (x1.ceil().min(frame.buf_w as f32).max(0.0)) as usize;
    let by1 = (y1.ceil().min(frame.buf_h as f32).max(0.0)) as usize;
    if bx0 >= bx1 || by0 >= by1 {
        return;
    }
    let (bw, bh) = (bx1 - bx0, by1 - by0);
    let mut acc = vec![0.0f32; bw * bh];

    // Coverage weight is 1 inside `inner` and falls smoothly to 0 at `r`
    // (feather 0 = hard edge, 1 = falloff from the center out).
    let inner = r * (1.0 - stroke.feather.clamp(0.0, 1.0));
    let flow = stroke.flow.clamp(0.0, 1.0);
    // Auto Mask needs this render's pixels; without them the stroke stamps
    // geometrically, exactly as before. Resolve one reference from pointer-down
    // for the entire stroke. Bounded viewports supply the exact sample;
    // legacy direct region callers may use the current stamp's local sample.
    let auto = if stroke.auto_mask {
        pixels.map(|p| p.disp)
    } else {
        None
    };
    let stroke_reference = auto.and_then(|d| {
        let (x, y, _) = pts[0];
        match pixels.and_then(|p| p.references) {
            Some(samples) => Some(samples[&reference_point(frame, x, y)]),
            None => sample_at(d, frame, x, y),
        }
    });
    for &(sx, sy, pressure) in &stamps {
        let deposit = flow * pressure;
        if deposit <= 0.0 {
            continue;
        }
        let reference = stroke_reference.or_else(|| auto.and_then(|d| sample_at(d, frame, sx, sy)));
        let (px, py) = (inv(sx, frame.origin.0), inv(sy, frame.origin.1));
        let ix0 = ((px - r - 0.5).floor().max(bx0 as f32)) as usize;
        let iy0 = ((py - r - 0.5).floor().max(by0 as f32)) as usize;
        let ix1 = ((px + r + 0.5).ceil().min(bx1 as f32).max(0.0)) as usize;
        let iy1 = ((py + r + 0.5).ceil().min(by1 as f32).max(0.0)) as usize;
        for iy in iy0..iy1 {
            for ix in ix0..ix1 {
                // Pixel-center distance to the stamp, computed on the
                // whole-frame grid so region renders see identical values.
                let cx = frame.origin.0 + ix as f32 + 0.5;
                let cy = frame.origin.1 + iy as f32 + 0.5;
                let d = ((cx - sx).powi(2) + (cy - sy).powi(2)).sqrt();
                let w = if d <= inner {
                    1.0
                } else if d >= r {
                    0.0
                } else {
                    1.0 - smoothstep(inner, r, d)
                };
                if w > 0.0 {
                    let gate = match (auto, reference) {
                        (Some(d), Some(r)) => auto_mask_weight(d[iy * frame.buf_w + ix], r),
                        _ => 1.0,
                    };
                    if gate > 0.0 {
                        acc[(iy - by0) * bw + (ix - bx0)] += deposit * w * gate;
                    }
                }
            }
        }
    }

    let density = stroke.density.clamp(0.0, 1.0);
    for iy in 0..bh {
        for ix in 0..bw {
            let s = acc[iy * bw + ix].min(density);
            if s <= 0.0 {
                continue;
            }
            let c = &mut cov[(by0 + iy) * frame.buf_w + (bx0 + ix)];
            *c = if stroke.erase {
                (*c - s).max(0.0)
            } else {
                (*c + s).min(1.0)
            };
        }
    }
}
