//! Local-adjustment mask rasterization: compile a [`Mask`]'s vector geometry
//! into a per-pixel `[0,1]` coverage buffer over one render's working-image
//! grid (see `render::develop_display`, which lerps each pixel toward the
//! mask's adjusted value by this coverage).
//!
//! # Coordinate story
//!
//! Strokes are stored in normalized `[0,1]` coordinates of the cropped,
//! oriented frame of the component's **anchor crop** — the crop that was
//! active when the component was authored (`MaskComponent::anchor`). Anchoring
//! is what keeps masks glued to image content when the crop later changes
//! (#270): the stored coordinates always mean the same oriented-frame pixels,
//! no matter what the *current* crop is. Coverage is applied in the render
//! tail, *before* the `CropAndGeometry` stage, so the rasterizer maps each
//! stroke point backwards: anchor's final frame → undo the anchor's
//! straighten/crop sampling (`Crop::uv_to_oriented`) → undo the effective
//! orientation (`geometry::apply_orientation`) → the whole-frame working
//! grid. The chain is rotations, mirrors, and translations only — never a
//! rescale — so a brush disc maps to an exact circle of the same radius, and
//! a stroke's `size` (a fraction of the anchor frame's long edge) converts to
//! one radius valid anywhere in the frame.
//!
//! The GUI's coverage overlay instead wants coverage over the *currently
//! displayed* (view-cropped) frame; [`FrameSpace::Final`] swaps the grid
//! mapping's last leg from "undo orientation into the working grid" to
//! "apply the view crop and scale to the overlay grid" while keeping the
//! anchor leg identical, so overlay and render agree disc-for-disc.
//!
//! All positions use a continuous convention where pixel `i` spans
//! `[i, i+1)` with its center at `i + 0.5` — the same convention as the
//! geometry samplers. Stamp placement along a stroke is spaced relative to
//! the radius, so coverage is a pure function of frame position: independent
//! of render resolution, and identical between a region render and the same
//! rect of a whole-frame render.
//!
//! # Auto Mask pixel dependence
//!
//! A [`BrushStroke`] with `auto_mask` set additionally depends on the
//! render's pre-local display-referred pixels (`disp`, threaded through
//! [`rasterize_with_range`]): every stamp gates on how close its covered pixel
//! is to the sample under the stroke's first recorded point. Holding one
//! reference for the full stroke keeps coverage on the initially selected
//! side when the pointer crosses an edge. When a region render does not contain
//! that first point, stamps fall back to their own local center samples; when
//! `disp` is `None`, Auto Mask remains inert.

use crate::develop::{BrushStroke, CombineOp, Crop, Mask, MaskComponent, MaskGeometry};
use crate::metadata::Orientation;
use crate::render::smoothstep;

/// Auto Mask tolerance band, as a fraction of the display cube's diagonal.
/// Inside `INNER` a stamp paints at full strength; past `OUTER` it paints
/// nothing; between, it rolls off with the same `smoothstep` the brush feather
/// uses, so an auto-masked edge reads as soft as a feathered one.
const AUTO_MASK_INNER: f32 = 0.10;
const AUTO_MASK_OUTER: f32 = 0.25;
/// 1/√3 — normalizes the RGB distance so a black-vs-white edge reads exactly 1.
const INV_SQRT3: f32 = 0.577_350_3;

/// Which grid a [`CoverageFrame`] rasterizes onto.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FrameSpace {
    /// The whole un-oriented working grid (the render tail): the mapping's
    /// last leg undoes the effective orientation.
    Working,
    /// The `view` crop's final (cropped, oriented) frame, scaled to the
    /// `buf_w`×`buf_h` grid (the GUI's coverage overlay). Pixel sampling
    /// (`sample_at`, Auto Mask) is not defined here — `full_w`/`full_h`/
    /// `origin` mean something else in this space — and it is unreachable in
    /// practice: the only constructor of `Final` is [`coverage_in_frame`],
    /// which always rasterizes with `disp: None`.
    Final { view: Crop },
}

/// Everything needed to place a component's normalized anchor-frame strokes
/// onto one rasterization grid.
#[derive(Clone)]
pub(crate) struct CoverageFrame {
    /// Whole-frame working dims at this render's downsample (what a
    /// region-less render of the same params produces). In
    /// [`FrameSpace::Final`] these are the photo's whole-frame dims in true
    /// pixels (any uniform scale: only direction and aspect matter there).
    pub full_w: usize,
    pub full_h: usize,
    /// This buffer's offset within the whole-frame working grid, in working
    /// pixels; (0,0) for whole-frame renders and always in `Final` space.
    pub origin: (f32, f32),
    /// The buffer being covered.
    pub buf_w: usize,
    pub buf_h: usize,
    /// Effective orientation (EXIF then the user override), as the
    /// `CropAndGeometry` stage will apply it downstream.
    pub orientation: Orientation,
    /// The **anchor** crop of the coordinates being placed. Construct with
    /// the settings' current crop (`Crop::default()` when none) — the
    /// fallback for un-anchored components — and the component fold swaps in
    /// each component's own anchor via [`Self::with_anchor`].
    pub crop: Crop,
    /// The grid being rasterized onto.
    pub space: FrameSpace,
}

impl CoverageFrame {
    /// This frame re-anchored to `anchor` (same grid, different stored-coord
    /// crop) — how the component fold applies per-component anchors.
    fn with_anchor(&self, anchor: Crop) -> CoverageFrame {
        CoverageFrame {
            crop: anchor,
            ..self.clone()
        }
    }

    /// Oriented whole-frame dims (what `apply_orientation` will produce).
    fn oriented_dims(&self) -> (f32, f32) {
        let (transpose, _, _) = self.orientation.decompose();
        if transpose {
            (self.full_h as f32, self.full_w as f32)
        } else {
            (self.full_w as f32, self.full_h as f32)
        }
    }

    /// The anchor's final-frame pixel extent, matching
    /// `apply_crop_straighten`'s output dims — the space stored coordinates
    /// are normalized to.
    fn final_dims(&self) -> (f32, f32) {
        let (ow, oh) = self.oriented_dims();
        self.crop.final_dims(ow, oh)
    }

    /// Stamp radius in grid pixels for a stroke `size` (fraction of the
    /// anchor frame's long edge). Exact at any resolution: the geometry
    /// chain never rescales, and `Final` grids apply one uniform scale.
    fn radius(&self, size: f32) -> f32 {
        let (fw, fh) = self.final_dims();
        let r = size * fw.max(fh);
        match &self.space {
            FrameSpace::Working => r,
            FrameSpace::Final { view } => {
                let (ow, oh) = self.oriented_dims();
                let (vw, vh) = view.final_dims(ow, oh);
                r * (self.buf_w.max(self.buf_h) as f32) / vw.max(vh)
            }
        }
    }

    /// Map a normalized point of the anchor's final frame to a position on
    /// the grid (before the `origin` offset): forward through the anchor's
    /// crop sampling into the oriented frame, then either undo the effective
    /// orientation (`Working`) or apply the view crop and grid scale
    /// (`Final`).
    fn to_frame(&self, u: f32, v: f32) -> (f32, f32) {
        let (ow, oh) = self.oriented_dims();
        let [sx, sy] = self.crop.uv_to_oriented([u, v], ow, oh);
        match &self.space {
            FrameSpace::Working => {
                // Undo the orientation: reverse the flips, then the transpose
                // (the inverse order of `apply_orientation`'s decomposition).
                let (transpose, flip_x, flip_y) = self.orientation.decompose();
                let (mut px, mut py) = (sx, sy);
                if flip_x {
                    px = ow - px;
                }
                if flip_y {
                    py = oh - py;
                }
                if transpose {
                    (py, px)
                } else {
                    (px, py)
                }
            }
            FrameSpace::Final { view } => {
                let [fu, fv] = view.oriented_to_uv([sx, sy], ow, oh);
                (fu * self.buf_w as f32, fv * self.buf_h as f32)
            }
        }
    }

    /// Map a grid position back to the anchor frame's normalized coords —
    /// the exact inverse of [`Self::to_frame`], for analytic geometry that
    /// evaluates coverage per grid pixel. Values may fall outside `[0,1]`
    /// for pixels the anchor frame doesn't cover.
    fn to_final(&self, wx: f32, wy: f32) -> (f32, f32) {
        let (ow, oh) = self.oriented_dims();
        let [px, py] = match &self.space {
            FrameSpace::Working => {
                // Undo orientation: reverse the transpose swap, then the
                // flips (the inverse order of `to_frame`'s final steps).
                let (transpose, flip_x, flip_y) = self.orientation.decompose();
                let (mut px, mut py) = if transpose { (wy, wx) } else { (wx, wy) };
                if flip_x {
                    px = ow - px;
                }
                if flip_y {
                    py = oh - py;
                }
                [px, py]
            }
            FrameSpace::Final { view } => {
                view.uv_to_oriented([wx / self.buf_w as f32, wy / self.buf_h as f32], ow, oh)
            }
        };
        let uv = self.crop.oriented_to_uv([px, py], ow, oh);
        (uv[0], uv[1])
    }
}

/// Rasterize one mask into a `[0,1]` coverage buffer over `frame`'s pixels
/// (row-major, `buf_w * buf_h`). Strokes composite in paint order.
pub(crate) fn rasterize_coverage(mask: &Mask, frame: &CoverageFrame) -> Vec<f32> {
    // No pixel data here: range gates pass through as 1.0 and Auto Mask is
    // inert. Pixel-aware render/preview callers use `rasterize_with_range`.
    rasterize_with_range(mask, frame, None, |_, _| 1.0)
}

/// Fold a mask's components into one `[0,1]` coverage buffer. Each component's
/// geometric coverage is optionally complemented (`invert`), scaled per pixel
/// by `range_gate(buffer_index, component)` (the render supplies a pixel-based
/// weight; the overlay passes 1.0), then combined with the running coverage by
/// its [`CombineOp`] — the first component is the base. The mask-level `invert`
/// complements the result. `disp` is the render's pre-local display-referred
/// buffer (`None` for pixel-less callers); it feeds Auto Mask brush strokes,
/// whose stable first-point reference the buffer-indexed `range_gate` closure
/// structurally cannot express.
pub(crate) fn rasterize_with_range(
    mask: &Mask,
    frame: &CoverageFrame,
    disp: Option<&[[f32; 3]]>,
    range_gate: impl Fn(usize, &MaskComponent) -> f32,
) -> Vec<f32> {
    let n = frame.buf_w * frame.buf_h;
    let mut cov = vec![0.0f32; n];
    for (ci, comp) in mask.components.iter().enumerate() {
        // Rasterize through the component's own anchor crop (#270); the
        // frame's constructed crop is only the fallback for un-anchored
        // (legacy in-memory) components.
        let anchored;
        let comp_frame = match comp.anchor {
            Some(a) if a != frame.crop => {
                anchored = frame.with_anchor(a);
                &anchored
            }
            _ => frame,
        };
        let mut c = geometry_coverage(&comp.geometry, comp_frame, disp);
        if comp.invert {
            for v in &mut c {
                *v = 1.0 - *v;
            }
        }
        for (i, v) in c.iter_mut().enumerate() {
            *v *= range_gate(i, comp).clamp(0.0, 1.0);
        }
        if ci == 0 {
            cov = c; // the base component composites onto empty coverage
            continue;
        }
        match comp.op {
            CombineOp::Add => {
                for i in 0..n {
                    cov[i] = cov[i].max(c[i]);
                }
            }
            CombineOp::Subtract => {
                for i in 0..n {
                    cov[i] *= 1.0 - c[i];
                }
            }
            CombineOp::Intersect => {
                for i in 0..n {
                    cov[i] *= c[i];
                }
            }
        }
    }
    if mask.invert {
        for c in &mut cov {
            *c = 1.0 - *c;
        }
    }
    cov
}

/// One component's geometric coverage (no combine, invert, or range). `disp`
/// is passed through to [`stamp_stroke`] for Auto Mask brush strokes; the
/// other geometry kinds are pure analytic functions of position and never
/// need it.
fn geometry_coverage(
    geometry: &MaskGeometry,
    frame: &CoverageFrame,
    disp: Option<&[[f32; 3]]>,
) -> Vec<f32> {
    let mut cov = vec![0.0f32; frame.buf_w * frame.buf_h];
    match geometry {
        MaskGeometry::Brush { strokes } => {
            for stroke in strokes {
                stamp_stroke(&mut cov, stroke, frame, disp);
            }
        }
        MaskGeometry::Linear { start, end } => fill_linear(&mut cov, *start, *end, frame),
        MaskGeometry::Radial {
            center,
            radius,
            feather,
            angle,
        } => fill_radial(&mut cov, *center, *radius, *feather, *angle, frame),
        MaskGeometry::Rect { min, max, feather } => {
            fill_rect(&mut cov, *min, *max, *feather, frame)
        }
        // `source` is a display label only; it never affects rasterization.
        MaskGeometry::Raster {
            width,
            height,
            data,
            source: _,
        } => fill_raster(&mut cov, *width, *height, data, frame),
    }
    cov
}

/// Axis-aligned rectangle coverage: 1 inside `[min, max]` (normalized frame
/// corners), feathering to 0 across each edge. The feather band per axis is a
/// fraction of that axis's half-extent, so `feather = 0` is a hard box and
/// `feather = 1` rolls all the way to the center — the same "fraction of the
/// size" convention as the radial gradient's `feather`.
fn fill_rect(cov: &mut [f32], min: [f32; 2], max: [f32; 2], feather: f32, frame: &CoverageFrame) {
    let (x0, x1) = (min[0].min(max[0]), min[0].max(max[0]));
    let (y0, y1) = (min[1].min(max[1]), min[1].max(max[1]));
    let f = feather.clamp(0.0, 1.0);
    let fx = (f * (x1 - x0) * 0.5).max(1e-6);
    let fy = (f * (y1 - y0) * 0.5).max(1e-6);
    for iy in 0..frame.buf_h {
        for ix in 0..frame.buf_w {
            let (u, v) = frame.to_final(
                frame.origin.0 + ix as f32 + 0.5,
                frame.origin.1 + iy as f32 + 0.5,
            );
            // Distance inside each pair of edges (negative outside the box).
            let dx = (u - x0).min(x1 - u);
            let dy = (v - y0).min(y1 - v);
            let wx = (dx / fx).clamp(0.0, 1.0);
            let wy = (dy / fy).clamp(0.0, 1.0);
            cov[iy * frame.buf_w + ix] = wx * wy;
        }
    }
}

/// Baked-raster coverage (P4 AI selections): bilinearly sample the stored
/// `width`×`height` `u8` grid at each buffer pixel's final-frame position. The
/// grid spans the full `[0,1]²` final frame with samples at texel centers
/// (`(i + 0.5) / width`), clamped at the edges; positions outside the final
/// frame read 0 — the raster was baked for the visible frame, so uncovered
/// working pixels carry no effect.
fn fill_raster(cov: &mut [f32], width: u32, height: u32, data: &[u8], frame: &CoverageFrame) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || data.len() < w * h {
        return; // malformed raster: no coverage rather than a panic
    }
    for iy in 0..frame.buf_h {
        for ix in 0..frame.buf_w {
            let (u, v) = frame.to_final(
                frame.origin.0 + ix as f32 + 0.5,
                frame.origin.1 + iy as f32 + 0.5,
            );
            if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                continue;
            }
            // Texel-center sampling: u=0 hits the center of column 0's left
            // half; clamp keeps the 2×2 fetch in bounds at the borders.
            let px = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let py = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
            let (x0, y0) = (px as usize, py as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (px - x0 as f32, py - y0 as f32);
            let s = |x: usize, y: usize| data[y * w + x] as f32 / 255.0;
            let top = s(x0, y0) * (1.0 - fx) + s(x1, y0) * fx;
            let bot = s(x0, y1) * (1.0 - fx) + s(x1, y1) * fx;
            cov[iy * frame.buf_w + ix] = top * (1.0 - fy) + bot * fy;
        }
    }
}

/// Linear-gradient coverage: each buffer pixel's final-frame position projects
/// onto the `start`→`end` axis (in final-frame *pixels*, so iso-coverage lines
/// are perpendicular on screen regardless of aspect); `t` clamps to `[0,1]`.
fn fill_linear(cov: &mut [f32], start: [f32; 2], end: [f32; 2], frame: &CoverageFrame) {
    let (fw, fh) = frame.final_dims();
    let (ax, ay) = (start[0] * fw, start[1] * fh);
    let (bx, by) = (end[0] * fw, end[1] * fh);
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    if len2 <= 0.0 {
        return; // degenerate (start == end): no gradient direction, leave at 0.
    }
    for iy in 0..frame.buf_h {
        for ix in 0..frame.buf_w {
            let (u, v) = frame.to_final(
                frame.origin.0 + ix as f32 + 0.5,
                frame.origin.1 + iy as f32 + 0.5,
            );
            let (px, py) = (u * fw - ax, v * fh - ay);
            let t = (px * dx + py * dy) / len2;
            cov[iy * frame.buf_w + ix] = t.clamp(0.0, 1.0);
        }
    }
}

/// Elliptical radial coverage: 1 inside the inner ellipse, feathering to 0 at
/// the boundary. `radius` is per-axis (fraction of width/height), so the
/// normalized-space ellipse test matches the shape the GUI laid out.
fn fill_radial(
    cov: &mut [f32],
    center: [f32; 2],
    radius: [f32; 2],
    feather: f32,
    angle: f32,
    frame: &CoverageFrame,
) {
    let (rx, ry) = (radius[0].max(1e-6), radius[1].max(1e-6));
    let inner = 1.0 - feather.clamp(0.0, 1.0);
    // Rotate the sample point into the ellipse's own frame before the per-axis
    // distance test: applying the inverse of a CCW rotation by `angle` is
    // (cos·dx + sin·dy, -sin·dx + cos·dy). The feather math is unchanged in the
    // rotated frame. Rotation is in normalized frame space (matching how radius
    // is stored), so a 90° rotation with radius `[a, b]` matches an unrotated
    // `[b, a]`.
    let (sin, cos) = angle.to_radians().sin_cos();
    for iy in 0..frame.buf_h {
        for ix in 0..frame.buf_w {
            let (u, v) = frame.to_final(
                frame.origin.0 + ix as f32 + 0.5,
                frame.origin.1 + iy as f32 + 0.5,
            );
            let dx = u - center[0];
            let dy = v - center[1];
            let rot_x = cos * dx + sin * dy;
            let rot_y = -sin * dx + cos * dy;
            let nx = rot_x / rx;
            let ny = rot_y / ry;
            let d = (nx * nx + ny * ny).sqrt();
            let w = if d <= inner {
                1.0
            } else if d >= 1.0 {
                0.0
            } else {
                1.0 - smoothstep(inner, 1.0, d)
            };
            cov[iy * frame.buf_w + ix] = w;
        }
    }
}

/// Rasterize a mask's coverage in the *currently displayed* (view-cropped,
/// oriented) frame — for the GUI's coverage overlay. `width`×`height` is the
/// overlay grid (any resolution: coverage is resolution-independent);
/// `oriented` is the photo's whole oriented frame in pixels and `view` the
/// crop being displayed — together they let components anchored under an
/// older crop land on the image content they were painted on (#270). The
/// result matches, disc-for-disc, the coverage the render tail applies (the
/// geometry chain never rescales; the overlay grid is one uniform scale).
/// Includes `invert`; the mask's `opacity` is left to the caller to fold
/// into the overlay tint.
pub fn coverage_in_frame(
    mask: &Mask,
    width: usize,
    height: usize,
    oriented: (usize, usize),
    view: Crop,
) -> Vec<f32> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let frame = CoverageFrame {
        // In `Final` space the whole-frame dims serve only direction/aspect,
        // in the *oriented* frame — so pass them pre-oriented with `Normal`.
        full_w: oriented.0.max(1),
        full_h: oriented.1.max(1),
        origin: (0.0, 0.0),
        buf_w: width,
        buf_h: height,
        orientation: Orientation::Normal,
        crop: view,
        space: FrameSpace::Final { view },
    };
    rasterize_coverage(mask, &frame)
}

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
fn auto_mask_weight(pixel: [f32; 3], reference: [f32; 3]) -> f32 {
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
/// `None` when this render's buffer doesn't hold it (region renders — the gate
/// then passes through at 1.0, see the module docs).
///
/// A stroke may legitimately spill past the frame edge — the GUI does not clamp
/// paint positions (`img_uv`), so dragging the brush off the photo records
/// stamp centers outside `[0, full)` — while the stamp's radius still reaches
/// back into the image. Those off-canvas centers clamp to the nearest
/// whole-frame pixel, whose color is the right reference for the part of the
/// stamp that does land on the photo; without this, an edge-of-frame stroke
/// would silently paint ungated. A center that is *inside* the frame but
/// outside this buffer is the region-render case instead: those pixels
/// genuinely aren't here, so the caller falls back to pure geometry.
fn sample_at(disp: &[[f32; 3]], frame: &CoverageFrame, wx: f32, wy: f32) -> Option<[f32; 3]> {
    debug_assert!(
        matches!(frame.space, FrameSpace::Working),
        "pixel sampling is only defined in working space (#270)"
    );
    let cx = wx.clamp(0.0, (frame.full_w as f32 - 1.0).max(0.0));
    let cy = wy.clamp(0.0, (frame.full_h as f32 - 1.0).max(0.0));
    let bx = (cx - frame.origin.0).floor();
    let by = (cy - frame.origin.1).floor();
    if bx < 0.0 || by < 0.0 {
        return None;
    }
    let (bx, by) = (bx as usize, by as usize);
    (bx < frame.buf_w && by < frame.buf_h).then(|| disp[by * frame.buf_w + bx])
}

/// Accumulate one stroke onto the mask: stamp soft discs along the polyline
/// into a bbox-bounded scratch (so `flow` accumulates and `density` clamps
/// per stroke), then add — or for `erase`, subtract — the stroke onto `cov`.
/// `disp` is the render's pre-local display-referred buffer; when the stroke
/// has `auto_mask` set, each stamp's deposit is additionally gated by how
/// close the pixel under it is to the sample under the stroke's first point
/// (see the module docs).
fn stamp_stroke(
    cov: &mut [f32],
    stroke: &BrushStroke,
    frame: &CoverageFrame,
    disp: Option<&[[f32; 3]]>,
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
    // for the entire stroke. A region that cannot see pointer-down falls back
    // to the current stamp's local sample rather than becoming ungated.
    let auto = if stroke.auto_mask { disp } else { None };
    let stroke_reference = auto.and_then(|d| sample_at(d, frame, pts[0].0, pts[0].1));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::develop::{CombineOp, LocalAdjustments, StrokePoint};

    /// An identity frame: no orientation, no crop, whole-frame buffer.
    fn frame(w: usize, h: usize) -> CoverageFrame {
        CoverageFrame {
            full_w: w,
            full_h: h,
            origin: (0.0, 0.0),
            buf_w: w,
            buf_h: h,
            orientation: Orientation::Normal,
            crop: Crop::default(),
            space: FrameSpace::Working,
        }
    }

    fn dot(pos: [f32; 2], size: f32, feather: f32, flow: f32, density: f32) -> BrushStroke {
        BrushStroke {
            points: vec![StrokePoint { pos, pressure: 1.0 }],
            size,
            feather,
            flow,
            density,
            erase: false,
            auto_mask: false,
        }
    }

    fn brush_mask(strokes: Vec<BrushStroke>) -> Mask {
        Mask::from_geometry(MaskGeometry::Brush { strokes })
    }

    fn at(cov: &[f32], w: usize, x: usize, y: usize) -> f32 {
        cov[y * w + x]
    }

    /// Buffer index of the maximum coverage value.
    fn argmax(cov: &[f32], w: usize) -> (usize, usize) {
        let (mut best, mut bx, mut by) = (f32::MIN, 0, 0);
        for (i, &v) in cov.iter().enumerate() {
            if v > best {
                best = v;
                bx = i % w;
                by = i / w;
            }
        }
        (bx, by)
    }

    #[test]
    fn hard_dot_covers_the_disc_and_nothing_else() {
        // Radius 0.25 * 40 = 10 px around the center of a 40x40.
        let f = frame(40, 40);
        let cov = rasterize_coverage(&brush_mask(vec![dot([0.5, 0.5], 0.25, 0.0, 1.0, 1.0)]), &f);
        assert_eq!(at(&cov, 40, 20, 20), 1.0, "center fully covered");
        assert_eq!(at(&cov, 40, 20 + 8, 20), 1.0, "inside the disc");
        assert_eq!(at(&cov, 40, 20 + 12, 20), 0.0, "outside the disc");
        assert_eq!(at(&cov, 40, 0, 0), 0.0, "far corner untouched");
    }

    #[test]
    fn feather_falls_off_monotonically_to_the_radius() {
        // Full feather: coverage decreases from the center out and hits zero
        // at the radius (10 px).
        let f = frame(40, 40);
        let cov = rasterize_coverage(&brush_mask(vec![dot([0.5, 0.5], 0.25, 1.0, 1.0, 1.0)]), &f);
        let mut prev = f32::MAX;
        for x in 20..32 {
            let v = at(&cov, 40, x, 20);
            assert!(v <= prev, "coverage rose at x={x}: {v} > {prev}");
            prev = v;
        }
        assert!(at(&cov, 40, 20, 20) > 0.9, "center near full");
        assert_eq!(at(&cov, 40, 32, 20), 0.0, "zero beyond the radius");
    }

    #[test]
    fn segment_stamps_leave_no_gaps() {
        // A fast two-point stroke across the frame: every pixel along the
        // path (well inside the endpoints) is fully covered, not a dotted
        // line of endpoint stamps.
        let f = frame(64, 16);
        let stroke = BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.1, 0.5],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.9, 0.5],
                    pressure: 1.0,
                },
            ],
            size: 0.05, // 3.2 px radius
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: false,
        };
        let cov = rasterize_coverage(&brush_mask(vec![stroke]), &f);
        for x in 8..56 {
            assert_eq!(at(&cov, 64, x, 8), 1.0, "gap on the stroke path at x={x}");
        }
    }

    #[test]
    fn flow_deposits_partially_and_density_caps_accumulation() {
        let f = frame(40, 40);
        // A single stamp at flow 0.25 deposits 0.25.
        let cov = rasterize_coverage(&brush_mask(vec![dot([0.5, 0.5], 0.25, 0.0, 0.25, 1.0)]), &f);
        assert!((at(&cov, 40, 20, 20) - 0.25).abs() < 1e-6);
        // Full flow accumulated along an overlapping stroke still clamps to
        // the stroke's density.
        let stroke = BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.3, 0.5],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.7, 0.5],
                    pressure: 1.0,
                },
            ],
            size: 0.25,
            feather: 0.0,
            flow: 1.0,
            density: 0.6,
            erase: false,
            auto_mask: false,
        };
        let cov = rasterize_coverage(&brush_mask(vec![stroke]), &f);
        assert!(
            (at(&cov, 40, 20, 20) - 0.6).abs() < 1e-6,
            "density caps the stroke"
        );
    }

    #[test]
    fn erase_subtracts_and_invert_complements() {
        let f = frame(40, 40);
        let mut erase = dot([0.5, 0.5], 0.1, 0.0, 1.0, 1.0);
        erase.erase = true;
        let cov = rasterize_coverage(
            &brush_mask(vec![dot([0.5, 0.5], 0.25, 0.0, 1.0, 1.0), erase]),
            &f,
        );
        assert_eq!(at(&cov, 40, 20, 20), 0.0, "erased center");
        assert_eq!(at(&cov, 40, 28, 20), 1.0, "painted ring survives");

        let mut inverted = brush_mask(vec![dot([0.5, 0.5], 0.25, 0.0, 1.0, 1.0)]);
        inverted.invert = true;
        let cov = rasterize_coverage(&inverted, &f);
        assert_eq!(at(&cov, 40, 20, 20), 0.0, "inverted disc is empty");
        assert_eq!(at(&cov, 40, 0, 0), 1.0, "inverted background is full");
    }

    #[test]
    fn coverage_is_resolution_independent() {
        // The same stroke rasterized at 1x and 2x resolution agrees when the
        // fine buffer is sampled at the coarse pixel centers (bilinear over
        // the 4 nearest fine pixels; a fully feathered edge keeps the
        // per-pixel variation small).
        let stroke = dot([0.4, 0.55], 0.3, 1.0, 1.0, 1.0);
        let coarse = rasterize_coverage(&brush_mask(vec![stroke.clone()]), &frame(40, 40));
        let fine = rasterize_coverage(&brush_mask(vec![stroke]), &frame(80, 80));
        for y in 0..40 {
            for x in 0..40 {
                // Coarse center (x+0.5, y+0.5) = fine position (2x+1, 2y+1),
                // the exact corner between 4 fine pixels — average them.
                let s = (at(&fine, 80, 2 * x, 2 * y)
                    + at(&fine, 80, 2 * x + 1, 2 * y)
                    + at(&fine, 80, 2 * x, 2 * y + 1)
                    + at(&fine, 80, 2 * x + 1, 2 * y + 1))
                    / 4.0;
                let c = at(&coarse, 40, x, y);
                assert!(
                    (c - s).abs() < 0.03,
                    "resolution disagreement at ({x},{y}): coarse {c} vs fine {s}"
                );
            }
        }
    }

    #[test]
    fn strokes_track_the_crop() {
        // Crop to the right half: a dot at the *final* frame's center must
        // land at 3/4 of the uncropped width.
        let mut f = frame(40, 40);
        f.crop = Crop {
            x: 0.5,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        };
        // (0.525, 0.5125) of the 20x40 final frame = crop px (10.5, 20.5) =
        // uncropped position (30.5, 20.5), the center of pixel (30, 20).
        let cov = rasterize_coverage(
            &brush_mask(vec![dot([0.525, 0.5125], 0.2, 1.0, 1.0, 1.0)]),
            &f,
        );
        assert_eq!(argmax(&cov, 40), (30, 20));
    }

    #[test]
    fn strokes_track_the_straighten_angle() {
        // A +90° full-frame straighten on a square: content rotates so that a
        // dot painted above the final center samples from the frame's left.
        let mut f = frame(41, 41);
        f.crop = Crop {
            angle: 90.0,
            ..Crop::default()
        };
        let cov = rasterize_coverage(&brush_mask(vec![dot([0.5, 0.25], 0.1, 1.0, 1.0, 1.0)]), &f);
        let (x, y) = argmax(&cov, 41);
        assert!(
            (x as i32 - 10).abs() <= 1 && (y as i32 - 20).abs() <= 1,
            "expected peak near (10, 20), got ({x}, {y})"
        );
    }

    #[test]
    fn strokes_track_the_orientation() {
        // An 8x4 sensor displayed at Rotate90 (portrait, 4x8): a dot at the
        // final frame's top-center maps back to the sensor's left-middle.
        // Forward Rotate90 = transpose then flip x; a final-frame position
        // (fx, fy) came from sensor position (fy, OH - fx) with OH = 8.
        let mut f = frame(80, 40);
        f.orientation = Orientation::Rotate90;
        // Final frame is 40x80. Position (19.5, 10.5) undoes Rotate90
        // (flip x: 40 − 19.5 = 20.5, then transpose) to sensor position
        // (10.5, 20.5) — the center of sensor pixel (10, 20).
        let cov = rasterize_coverage(
            &brush_mask(vec![dot([0.4875, 0.13125], 0.05, 1.0, 1.0, 1.0)]),
            &f,
        );
        assert_eq!(argmax(&cov, 80), (10, 20));
    }

    #[test]
    fn coverage_in_frame_is_the_identity_frame_rasterization() {
        // The public overlay helper builds an identity `CoverageFrame`, so it
        // agrees exactly with rasterizing over the same-size identity frame.
        let mask = brush_mask(vec![dot([0.5, 0.5], 0.25, 0.0, 1.0, 1.0)]);
        let via_public = coverage_in_frame(&mask, 40, 40, (40, 40), Crop::default());
        let via_engine = rasterize_coverage(&mask, &frame(40, 40));
        assert_eq!(via_public, via_engine);
        assert_eq!(at(&via_public, 40, 20, 20), 1.0, "center covered");
        assert_eq!(at(&via_public, 40, 0, 0), 0.0, "far corner untouched");

        // `invert` carries through, and degenerate dims yield an empty buffer.
        let mut inverted = mask;
        inverted.invert = true;
        let inv = coverage_in_frame(&inverted, 40, 40, (40, 40), Crop::default());
        assert_eq!(at(&inv, 40, 20, 20), 0.0, "inverted disc is empty");
        assert_eq!(at(&inv, 40, 0, 0), 1.0, "inverted background is full");
        assert!(coverage_in_frame(&inverted, 0, 10, (10, 10), Crop::default()).is_empty());
        assert!(coverage_in_frame(&inverted, 10, 0, (10, 10), Crop::default()).is_empty());
    }

    fn linear_mask(start: [f32; 2], end: [f32; 2]) -> Mask {
        Mask::from_geometry(MaskGeometry::Linear { start, end })
    }

    fn radial_mask(center: [f32; 2], radius: [f32; 2], feather: f32) -> Mask {
        radial_mask_rot(center, radius, feather, 0.0)
    }

    fn radial_mask_rot(center: [f32; 2], radius: [f32; 2], feather: f32, angle: f32) -> Mask {
        Mask::from_geometry(MaskGeometry::Radial {
            center,
            radius,
            feather,
            angle,
        })
    }

    fn raster_mask(width: u32, height: u32, coverage: &[f32]) -> Mask {
        Mask::from_geometry(MaskGeometry::raster_from_coverage(width, height, coverage))
    }

    fn rect_mask(min: [f32; 2], max: [f32; 2], feather: f32) -> Mask {
        Mask::from_geometry(MaskGeometry::Rect { min, max, feather })
    }

    #[test]
    fn raster_interpolates_bilinearly_between_texels() {
        // A 2x1 raster [0, 1]: texel centers sit at u = 0.25 and 0.75, so
        // coverage clamps to 0/1 outside them and ramps linearly between.
        let f = frame(40, 40);
        let cov = rasterize_coverage(&raster_mask(2, 1, &[0.0, 1.0]), &f);
        assert_eq!(at(&cov, 40, 0, 20), 0.0, "left edge clamps to texel 0");
        assert_eq!(at(&cov, 40, 39, 20), 1.0, "right edge clamps to texel 1");
        let mid = at(&cov, 40, 20, 20);
        assert!(
            (mid - 0.525).abs() < 0.02,
            "center of the ramp should be ~mid coverage, got {mid}"
        );
        let mut prev = -1.0;
        for x in 0..40 {
            let v = at(&cov, 40, x, 20);
            assert!(v >= prev, "raster ramp not monotonic at x={x}");
            prev = v;
        }
        // Rows are identical: a 2x1 grid has no vertical variation.
        assert_eq!(at(&cov, 40, 20, 0), at(&cov, 40, 20, 39));
    }

    #[test]
    fn raster_of_a_linear_ramp_matches_the_analytic_gradient_under_crop_and_orientation() {
        // Bake the analytic linear gradient into a raster at decent
        // resolution, then rasterize both under a rotated crop + Rotate90 —
        // the baked raster must reproduce the analytic coverage through the
        // same to_final mapping (this is the whole point of storing AI
        // coverage as a final-frame raster).
        let analytic = linear_mask([0.15, 0.2], [0.85, 0.8]);
        // Bake at the target frame's final aspect: the linear gradient's
        // iso-lines are defined in final-frame *pixels* (perpendicular on
        // screen), so a bake at a different aspect encodes a different
        // gradient direction. The frame below is 61x47 at Rotate90 (oriented
        // 47x61) cropped 0.7x0.6 -> a 32.9x36.6 px final frame; bake at 10x.
        let baked = {
            let grid = coverage_in_frame(&analytic, 329, 366, (329, 366), Crop::default());
            raster_mask(329, 366, &grid)
        };
        let f = CoverageFrame {
            full_w: 61,
            full_h: 47,
            origin: (0.0, 0.0),
            buf_w: 61,
            buf_h: 47,
            orientation: Orientation::Rotate90,
            crop: Crop {
                x: 0.1,
                y: 0.15,
                width: 0.7,
                height: 0.6,
                angle: 8.0,
            },
            space: FrameSpace::Working,
        };
        let want = rasterize_coverage(&analytic, &f);
        let got = rasterize_coverage(&baked, &f);
        // Compare only pixels the final frame shows: outside it the analytic
        // gradient still evaluates (harmlessly — those pixels are cropped
        // away) while a baked raster deliberately reads 0, so they differ by
        // design where nobody can see. Inset from the frame edge to dodge
        // texel-clamp slack at the exact boundary.
        let (mut worst, mut compared) = (0f32, 0usize);
        for iy in 0..f.buf_h {
            for ix in 0..f.buf_w {
                let (u, v) = f.to_final(ix as f32 + 0.5, iy as f32 + 0.5);
                if !(0.02..=0.98).contains(&u) || !(0.02..=0.98).contains(&v) {
                    continue;
                }
                let i = iy * f.buf_w + ix;
                worst = worst.max((want[i] - got[i]).abs());
                compared += 1;
            }
        }
        assert!(
            compared > 500,
            "too few in-frame pixels compared: {compared}"
        );
        // Quantization (1/255) + bilinear resampling slack only.
        assert!(
            worst < 0.02,
            "baked raster diverges from the analytic gradient by {worst}"
        );
    }

    #[test]
    fn malformed_raster_yields_no_coverage() {
        // Data shorter than width*height (or empty dims) must not panic and
        // must cover nothing.
        let f = frame(8, 8);
        for geometry in [
            MaskGeometry::Raster {
                width: 4,
                height: 4,
                data: vec![255; 3], // truncated
                source: None,
            },
            MaskGeometry::Raster {
                width: 0,
                height: 4,
                data: Vec::new(),
                source: None,
            },
        ] {
            let cov = rasterize_coverage(&Mask::from_geometry(geometry), &f);
            assert!(cov.iter().all(|&c| c == 0.0));
        }
    }

    #[test]
    fn raster_quantizes_and_clamps_coverage() {
        // Out-of-range inputs clamp; in-range values survive the u8 round
        // trip to within 1/255 (sampled at the texel center).
        let geometry = MaskGeometry::raster_from_coverage(2, 1, &[-0.5, 1.5]);
        let MaskGeometry::Raster { ref data, .. } = geometry else {
            panic!("raster_from_coverage must produce a raster");
        };
        assert_eq!(data.as_slice(), &[0, 255]);

        let geometry = MaskGeometry::raster_from_coverage(1, 1, &[0.4]);
        let f = frame(3, 3);
        let cov = rasterize_coverage(&Mask::from_geometry(geometry), &f);
        assert!((at(&cov, 3, 1, 1) - 0.4).abs() < 1.0 / 255.0);
    }

    #[test]
    fn to_final_is_the_exact_inverse_of_to_frame() {
        // The analytic geometry maps working pixels back to final-frame coords
        // with `to_final`; guard it against `to_frame` (used for brushes) with a
        // round trip through several orientations and a rotated crop.
        let crops = [
            Crop::default(),
            Crop {
                x: 0.2,
                y: 0.1,
                width: 0.6,
                height: 0.7,
                angle: 12.0,
            },
        ];
        for orientation in [
            Orientation::Normal,
            Orientation::Rotate90,
            Orientation::Rotate180,
            Orientation::MirrorHorizontal,
        ] {
            for crop in crops {
                let f = CoverageFrame {
                    full_w: 53,
                    full_h: 37,
                    origin: (0.0, 0.0),
                    buf_w: 53,
                    buf_h: 37,
                    orientation,
                    crop,
                    space: FrameSpace::Working,
                };
                for &(u, v) in &[(0.1, 0.2), (0.5, 0.5), (0.8, 0.35), (0.3, 0.9)] {
                    let (wx, wy) = f.to_frame(u, v);
                    let (u2, v2) = f.to_final(wx, wy);
                    assert!(
                        (u - u2).abs() < 1e-4 && (v - v2).abs() < 1e-4,
                        "round trip failed for {orientation:?} {crop:?} at ({u},{v}) -> ({u2},{v2})"
                    );
                }
            }
        }
    }

    #[test]
    fn linear_gradient_ramps_from_start_to_end() {
        // A left→right gradient over a 40×40 identity frame: 0 at the left edge,
        // 1 at the right, monotonically rising, and flat along each column.
        let cov = rasterize_coverage(&linear_mask([0.0, 0.5], [1.0, 0.5]), &frame(40, 40));
        assert!(at(&cov, 40, 0, 20) < 0.05, "≈0 at the start line");
        assert!(at(&cov, 40, 39, 20) > 0.95, "≈1 at the end line");
        assert!((at(&cov, 40, 20, 20) - 0.5125).abs() < 0.02, "≈½ midway");
        let mut prev = -1.0;
        for x in 0..40 {
            let c = at(&cov, 40, x, 20);
            assert!(c >= prev - 1e-6, "coverage dipped at x={x}");
            prev = c;
            // Flat down each column (gradient is perpendicular to start→end).
            assert!((at(&cov, 40, x, 5) - c).abs() < 1e-4, "column {x} not flat");
        }

        // A degenerate zero-length gradient leaves the buffer empty.
        let z = rasterize_coverage(&linear_mask([0.5, 0.5], [0.5, 0.5]), &frame(8, 8));
        assert!(z.iter().all(|&c| c == 0.0));
    }

    #[test]
    fn rect_covers_inside_and_clears_outside() {
        // Hard-edged rectangle over the middle half of a 40×40 identity frame:
        // full inside [0.25,0.75]², zero outside, with a near-step edge.
        let cov = rasterize_coverage(&rect_mask([0.25, 0.25], [0.75, 0.75], 0.0), &frame(40, 40));
        assert_eq!(at(&cov, 40, 20, 20), 1.0, "full at the center");
        assert_eq!(at(&cov, 40, 14, 14), 1.0, "inside a corner of the box");
        assert_eq!(at(&cov, 40, 4, 20), 0.0, "left of the box is clear");
        assert_eq!(at(&cov, 40, 20, 38), 0.0, "below the box is clear");
        assert_eq!(at(&cov, 40, 2, 2), 0.0, "outside corner clear");

        // Feathering rolls the edge off gradually and monotonically inward.
        let soft = rasterize_coverage(&rect_mask([0.2, 0.2], [0.8, 0.8], 1.0), &frame(40, 40));
        assert!(
            at(&soft, 40, 20, 20) > 0.9,
            "feathered center still near full"
        );
        let mut prev = f32::MAX;
        for x in 20..34 {
            let c = at(&soft, 40, x, 20);
            assert!(c <= prev + 1e-6, "feathered coverage rose at x={x}");
            prev = c;
        }
    }

    #[test]
    fn intersect_with_rect_constrains_the_mask_to_the_region() {
        // AC #267: intersecting a full-frame base with a rectangle leaves the
        // adjustment applying only inside the rectangle. A left→right linear
        // base (coverage ≈1 on the right half) intersected with the middle box
        // keeps coverage only where BOTH are set — inside the box — and clears
        // it everywhere outside, including the base-covered region to its right.
        let mut m = linear_mask([0.0, 0.5], [1.0, 0.5]);
        m.components.push(MaskComponent::with_op(
            MaskGeometry::Rect {
                min: [0.4, 0.4],
                max: [0.6, 0.6],
                feather: 0.0,
            },
            CombineOp::Intersect,
        ));
        let cov = rasterize_coverage(&m, &frame(40, 40));
        // Inside the box on the bright (right) side of the gradient: kept.
        assert!(
            at(&cov, 40, 23, 20) > 0.5,
            "inside the rect the base survives"
        );
        // Right of the box, where the base alone would be ≈1: cleared by intersect.
        assert_eq!(
            at(&cov, 40, 34, 20),
            0.0,
            "outside the rect the mask is empty"
        );
        // Left of the box: base is low AND outside rect → cleared.
        assert_eq!(at(&cov, 40, 6, 20), 0.0, "left of the rect is empty too");
    }

    #[test]
    fn radial_falls_off_from_center_to_the_ellipse_edge() {
        // Hard-edged disc (feather 0), radius 0.25 of each axis on a 40×40.
        let cov = rasterize_coverage(&radial_mask([0.5, 0.5], [0.25, 0.25], 0.0), &frame(40, 40));
        assert_eq!(at(&cov, 40, 20, 20), 1.0, "full at the center");
        assert_eq!(at(&cov, 40, 28, 20), 1.0, "inside the ellipse (d≈0.75)");
        assert_eq!(at(&cov, 40, 34, 20), 0.0, "outside the ellipse (d≈1.35)");
        assert_eq!(at(&cov, 40, 0, 0), 0.0, "far corner clear");

        // Feathering makes the falloff gradual and monotonic toward the edge.
        let soft = rasterize_coverage(&radial_mask([0.5, 0.5], [0.3, 0.3], 1.0), &frame(40, 40));
        let mut prev = f32::MAX;
        for x in 20..32 {
            let c = at(&soft, 40, x, 20);
            assert!(c <= prev + 1e-6, "feathered coverage rose at x={x}");
            prev = c;
        }
        assert!(at(&soft, 40, 20, 20) > 0.9, "soft center still near full");
    }

    #[test]
    fn rotating_a_radial_90_degrees_swaps_its_axes() {
        // On a square frame, a 90°-rotated ellipse with radius [a, b] must match
        // the unrotated ellipse with radius [b, a], pixel for pixel (#244's
        // reference identity). Uses distinct per-axis radii so the rotation is
        // observable rather than a no-op circle.
        let rotated = rasterize_coverage(
            &radial_mask_rot([0.5, 0.5], [0.3, 0.15], 0.4, 90.0),
            &frame(48, 48),
        );
        let swapped =
            rasterize_coverage(&radial_mask([0.5, 0.5], [0.15, 0.3], 0.4), &frame(48, 48));
        for (a, b) in rotated.iter().zip(swapped.iter()) {
            assert!((a - b).abs() < 1e-5, "rotated {a} vs swapped {b}");
        }
    }

    #[test]
    fn rotating_a_radial_actually_changes_coverage() {
        // A non-circular ellipse rotated 45° must differ from its unrotated form
        // somewhere — guards against `angle` being silently ignored.
        let straight =
            rasterize_coverage(&radial_mask([0.5, 0.5], [0.35, 0.12], 0.3), &frame(48, 48));
        let tilted = rasterize_coverage(
            &radial_mask_rot([0.5, 0.5], [0.35, 0.12], 0.3, 45.0),
            &frame(48, 48),
        );
        assert!(
            straight
                .iter()
                .zip(tilted.iter())
                .any(|(a, b)| (a - b).abs() > 0.1),
            "a 45° tilt should change coverage"
        );
    }

    #[test]
    fn analytic_coverage_is_resolution_independent() {
        // The same gradient at 1× and 2× agrees at the shared pixel centers —
        // coverage is a pure function of the final-frame position.
        for mask in [
            linear_mask([0.2, 0.1], [0.8, 0.9]),
            radial_mask([0.45, 0.55], [0.3, 0.2], 0.6),
        ] {
            let coarse = rasterize_coverage(&mask, &frame(30, 30));
            let fine = rasterize_coverage(&mask, &frame(60, 60));
            for y in 0..30 {
                for x in 0..30 {
                    let s = (at(&fine, 60, 2 * x, 2 * y)
                        + at(&fine, 60, 2 * x + 1, 2 * y)
                        + at(&fine, 60, 2 * x, 2 * y + 1)
                        + at(&fine, 60, 2 * x + 1, 2 * y + 1))
                        / 4.0;
                    let c = at(&coarse, 30, x, y);
                    assert!(
                        (c - s).abs() < 0.03,
                        "resolution disagreement at ({x},{y}): {c} vs {s}"
                    );
                }
            }
        }
    }

    #[test]
    fn gradient_region_matches_the_full_buffer() {
        // Region == full-rect invariant, extended to analytic geometry.
        let mask = radial_mask([0.5, 0.4], [0.35, 0.25], 0.5);
        let full = rasterize_coverage(&mask, &frame(48, 32));
        let mut region = frame(48, 32);
        region.origin = (13.0, 5.0);
        region.buf_w = 20;
        region.buf_h = 16;
        let sub = rasterize_coverage(&mask, &region);
        for y in 0..16 {
            for x in 0..20 {
                assert_eq!(
                    at(&sub, 20, x, y),
                    at(&full, 48, x + 13, y + 5),
                    "region coverage differs at ({x},{y})"
                );
            }
        }
    }

    /// A mask combining two components: base disc A, then disc B under `op`.
    fn two_disc_mask(op: CombineOp) -> Mask {
        let a = MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![dot([0.4, 0.5], 0.2, 0.0, 1.0, 1.0)],
        });
        let b = MaskComponent {
            geometry: MaskGeometry::Brush {
                strokes: vec![dot([0.6, 0.5], 0.2, 0.0, 1.0, 1.0)],
            },
            op,
            invert: false,
            range: None,
            anchor: None,
        };
        Mask {
            components: vec![a, b],
            adjustments: LocalAdjustments::default(),
            invert: false,
            opacity: 1.0,
        }
    }

    #[test]
    fn components_combine_by_op() {
        // A ≈ x∈[8,24], B ≈ x∈[16,32] at y=20 on a 40×40; overlap x∈[16,24].
        let f = frame(40, 40);
        let add = rasterize_coverage(&two_disc_mask(CombineOp::Add), &f);
        assert_eq!(at(&add, 40, 12, 20), 1.0, "add: A-only covered");
        assert_eq!(at(&add, 40, 28, 20), 1.0, "add: B-only covered");
        assert_eq!(at(&add, 40, 20, 20), 1.0, "add: overlap covered");

        let sub = rasterize_coverage(&two_disc_mask(CombineOp::Subtract), &f);
        assert_eq!(at(&sub, 40, 12, 20), 1.0, "subtract: A-only survives");
        assert_eq!(at(&sub, 40, 20, 20), 0.0, "subtract: overlap removed");
        assert_eq!(at(&sub, 40, 28, 20), 0.0, "subtract: B-only never in base");

        let int = rasterize_coverage(&two_disc_mask(CombineOp::Intersect), &f);
        assert_eq!(at(&int, 40, 12, 20), 0.0, "intersect: A-only dropped");
        assert_eq!(at(&int, 40, 20, 20), 1.0, "intersect: overlap kept");
        assert_eq!(at(&int, 40, 28, 20), 0.0, "intersect: B-only dropped");
    }

    #[test]
    fn range_gate_scales_component_coverage() {
        // The render supplies a per-pixel range weight; here a synthetic gate
        // halves the left half of the buffer and leaves the right untouched.
        let mask = brush_mask(vec![dot([0.5, 0.5], 0.5, 0.0, 1.0, 1.0)]);
        let f = frame(40, 40);
        let base = rasterize_with_range(&mask, &f, None, |_, _| 1.0);
        let gated = rasterize_with_range(
            &mask,
            &f,
            None,
            |i, _| if (i % 40) < 20 { 0.5 } else { 1.0 },
        );
        assert!(
            at(&base, 40, 10, 20) > 0.0 && at(&base, 40, 30, 20) > 0.0,
            "both covered"
        );
        assert!(
            (at(&gated, 40, 10, 20) - 0.5 * at(&base, 40, 10, 20)).abs() < 1e-6,
            "left halved"
        );
        assert_eq!(
            at(&gated, 40, 30, 20),
            at(&base, 40, 30, 20),
            "right unchanged"
        );
    }

    #[test]
    fn region_buffer_matches_the_same_rect_of_the_full_buffer() {
        // Rasterize whole-frame, then a shifted sub-rect buffer of the same
        // frame: coverage must be bit-identical over the overlap (the render
        // pipeline's region == full-rect invariant, extended to masks).
        let mask = brush_mask(vec![dot([0.45, 0.5], 0.2, 0.7, 0.8, 1.0)]);
        let full = rasterize_coverage(&mask, &frame(48, 32));
        let mut region = frame(48, 32);
        region.origin = (13.0, 5.0);
        region.buf_w = 20;
        region.buf_h = 16;
        let sub = rasterize_coverage(&mask, &region);
        for y in 0..16 {
            for x in 0..20 {
                assert_eq!(
                    at(&sub, 20, x, y),
                    at(&full, 48, x + 13, y + 5),
                    "region coverage differs at ({x},{y})"
                );
            }
        }
    }

    /// A `w`×`h` display buffer, black left of `edge_x` and white right of it —
    /// the hard color boundary Auto Mask must snap to.
    fn edge_disp(w: usize, h: usize, edge_x: usize) -> Vec<[f32; 3]> {
        (0..w * h)
            .map(|i| if i % w < edge_x { [0.0; 3] } else { [1.0; 3] })
            .collect()
    }

    /// Slice a `w`×`h` sub-rect out of a row-major `disp` buffer of width
    /// `full_w`, starting at `(ox, oy)` — used to build a region render's own
    /// `disp` from the same pixels the whole-frame render sees.
    fn slice_disp(
        full: &[[f32; 3]],
        full_w: usize,
        ox: usize,
        oy: usize,
        w: usize,
        h: usize,
    ) -> Vec<[f32; 3]> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| full[(oy + y) * full_w + (ox + x)]))
            .collect()
    }

    /// The T1 auto-mask stroke: a 0.15-radius brush dragged left-to-right
    /// across a 64×16 frame, ending just past the hard color edge at x=32.
    fn edge_probe_stroke(auto_mask: bool) -> BrushStroke {
        BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.10, 0.5],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.45, 0.5],
                    pressure: 1.0,
                },
            ],
            size: 0.15,
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask,
        }
    }

    #[test]
    fn auto_mask_stops_a_stroke_at_a_color_edge() {
        // 64x16 frame, hard black/white edge at x=32. A stroke dragged from
        // x=6.4 to x=28.8 (radius 9.6) has its last stamp's geometric reach
        // cross the edge into the bright side.
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 32);

        let on = brush_mask(vec![edge_probe_stroke(true)]);
        let off = brush_mask(vec![edge_probe_stroke(false)]);
        let cov_on = rasterize_with_range(&on, &f, Some(&disp), |_, _| 1.0);
        let cov_off = rasterize_with_range(&off, &f, Some(&disp), |_, _| 1.0);

        // Dark side, within the stroke: fully painted whether or not Auto
        // Mask is on (the pixel matches the stroke's pointer-down reference).
        assert!(
            at(&cov_on, 64, 28, 8) > 0.9,
            "auto mask on: dark side painted"
        );
        assert!(
            at(&cov_off, 64, 28, 8) > 0.9,
            "auto mask off: dark side painted"
        );

        // Bright side, still inside the last stamp's geometric radius: Auto
        // Mask stops the stroke there (the stamp's dark reference rejects the
        // bright pixel); without it, the stroke bleeds across the edge.
        assert_eq!(
            at(&cov_on, 64, 36, 8),
            0.0,
            "auto mask on: stroke stops at the edge"
        );
        assert!(
            at(&cov_off, 64, 36, 8) > 0.0,
            "auto mask off: stroke bleeds across the edge (test would be vacuous otherwise)"
        );
    }

    #[test]
    fn auto_mask_crossing_pointer_keeps_first_point_reference() {
        // The pointer starts on black and crosses well into white. Per-stamp
        // resampling incorrectly retargets the white side; Auto Mask must hold
        // the pointer-down sample for the whole stroke.
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 32);
        let crossing = |auto_mask| BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.10, 0.5],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.85, 0.5],
                    pressure: 1.0,
                },
            ],
            size: 0.10,
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask,
        };

        let on = rasterize_with_range(
            &brush_mask(vec![crossing(true)]),
            &f,
            Some(&disp),
            |_, _| 1.0,
        );
        let off = rasterize_with_range(
            &brush_mask(vec![crossing(false)]),
            &f,
            Some(&disp),
            |_, _| 1.0,
        );

        assert!(
            at(&on, 64, 20, 8) > 0.9,
            "the initially sampled black region remains painted"
        );
        assert_eq!(
            at(&on, 64, 50, 8),
            0.0,
            "crossing the edge must not retarget Auto Mask to white"
        );
        assert!(
            at(&off, 64, 50, 8) > 0.9,
            "the same stroke paints white when Auto Mask is disabled"
        );
    }

    #[test]
    fn saved_auto_mask_stroke_adopts_first_point_semantics_without_schema_change() {
        let stroke: BrushStroke = serde_json::from_str(
            r#"{
                "points": [
                    {"pos": [0.10, 0.5], "pressure": 1.0},
                    {"pos": [0.85, 0.5], "pressure": 1.0}
                ],
                "size": 0.10,
                "feather": 0.0,
                "flow": 1.0,
                "density": 1.0,
                "erase": false,
                "auto_mask": true
            }"#,
        )
        .unwrap();
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 32);
        let coverage = rasterize_with_range(&brush_mask(vec![stroke]), &f, Some(&disp), |_, _| 1.0);

        assert_eq!(
            at(&coverage, 64, 50, 8),
            0.0,
            "an existing serialized stroke renders with corrected first-point semantics"
        );
    }

    #[test]
    fn auto_mask_gates_erase_strokes_the_same_way() {
        // Same 64x16 edge frame. A wide additive stroke (Auto Mask off) paints
        // the whole band, then an auto-masked erase stroke — geometrically
        // reaching across the edge, same as the T1 probe — carves back only
        // the dark-colored pixels it actually sampled.
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 32);

        let wide = BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.02, 0.5],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.98, 0.5],
                    pressure: 1.0,
                },
            ],
            size: 0.5,
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: false,
        };
        let mut erase = edge_probe_stroke(true);
        erase.erase = true;

        let mask = brush_mask(vec![wide, erase]);
        let cov = rasterize_with_range(&mask, &f, Some(&disp), |_, _| 1.0);

        assert_eq!(at(&cov, 64, 28, 8), 0.0, "dark side erased to zero");
        assert_eq!(
            at(&cov, 64, 36, 8),
            1.0,
            "bright side retains full coverage: the erase gate rejected it"
        );
    }

    #[test]
    fn auto_mask_is_inert_without_pixel_data() {
        // The pixel-less path (`rasterize_coverage`) supplies no pixel data, so
        // an auto-masked stroke and its auto_mask:false twin must rasterize
        // identically — Auto Mask has nothing to gate on.
        let on = brush_mask(vec![edge_probe_stroke(true)]);
        let off = brush_mask(vec![edge_probe_stroke(false)]);
        let f = frame(64, 16);
        let cov_on = rasterize_coverage(&on, &f);
        let cov_off = rasterize_coverage(&off, &f);
        assert_eq!(cov_on, cov_off, "auto mask must be inert with no disp");
    }

    #[test]
    fn auto_mask_off_leaves_coverage_bit_identical() {
        // An auto_mask:false stroke must render identically whether or not a
        // pre-local buffer happens to be available — the gate never engages.
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 32);
        let mask = brush_mask(vec![edge_probe_stroke(false)]);
        let with_disp = rasterize_with_range(&mask, &f, Some(&disp), |_, _| 1.0);
        let without_disp = rasterize_with_range(&mask, &f, None, |_, _| 1.0);
        assert_eq!(with_disp, without_disp);
    }

    #[test]
    fn auto_mask_gates_stamps_whose_centers_spill_past_the_frame_edge() {
        // The GUI does not clamp paint positions (`img_uv` — dragging off the
        // photo is allowed and records off-canvas stamp centers), so a stamp
        // centered outside the frame can still reach back into it. Such a
        // stamp must gate on the nearest in-frame pixel, not paint ungated:
        // otherwise Auto Mask silently stops working within one brush radius
        // of the border.
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 10); // dark left of x=10, bright right

        // One stamp centered 3.2 px off the left edge, radius 16 — its disc
        // spans x = -19.2..12.8, crossing the color edge at x=10. The nearest
        // in-frame pixel (column 0) is dark, so the bright side must stay out.
        let spill = |auto_mask: bool| BrushStroke {
            points: vec![StrokePoint {
                pos: [-0.05, 0.5],
                pressure: 1.0,
            }],
            size: 0.25,
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask,
        };
        let on = rasterize_with_range(&brush_mask(vec![spill(true)]), &f, Some(&disp), |_, _| 1.0);
        let off =
            rasterize_with_range(&brush_mask(vec![spill(false)]), &f, Some(&disp), |_, _| 1.0);

        assert!(
            at(&on, 64, 5, 8) > 0.9,
            "dark side (matching the clamped reference) still paints"
        );
        assert_eq!(
            at(&on, 64, 11, 8),
            0.0,
            "off-canvas stamp must still stop at the color edge"
        );
        assert!(
            at(&off, 64, 11, 8) > 0.0,
            "auto mask off: the stamp bleeds across (test would be vacuous otherwise)"
        );
    }

    #[test]
    fn auto_mask_region_matches_the_same_rect_of_the_full_buffer() {
        // Same invariant as `region_buffer_matches_the_same_rect_of_the_full_buffer`,
        // extended to an auto-masked stroke: every stamp center must lie
        // inside the region buffer for the fallback-to-1.0 boundary case
        // (Decision D4) not to apply.
        let disp = edge_disp(48, 32, 24);
        let stroke = BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.35, 0.4],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.55, 0.55],
                    pressure: 1.0,
                },
            ],
            size: 0.1,
            feather: 0.3,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: true,
        };
        let mask = brush_mask(vec![stroke]);
        let full = rasterize_with_range(&mask, &frame(48, 32), Some(&disp), |_, _| 1.0);

        let mut region = frame(48, 32);
        region.origin = (13.0, 5.0);
        region.buf_w = 20;
        region.buf_h = 16;
        let region_disp = slice_disp(&disp, 48, 13, 5, 20, 16);
        let sub = rasterize_with_range(&mask, &region, Some(&region_disp), |_, _| 1.0);

        for y in 0..16 {
            for x in 0..20 {
                assert_eq!(
                    at(&sub, 20, x, y),
                    at(&full, 48, x + 13, y + 5),
                    "auto-mask region coverage differs at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn auto_mask_region_without_first_point_uses_local_stamp_fallback() {
        let f = frame(64, 16);
        let disp = edge_disp(64, 16, 32);
        let stroke = BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.10, 0.5],
                    pressure: 1.0,
                },
                StrokePoint {
                    pos: [0.85, 0.5],
                    pressure: 1.0,
                },
            ],
            size: 0.10,
            feather: 0.0,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: true,
        };
        let mask = brush_mask(vec![stroke]);
        let full = rasterize_with_range(&mask, &f, Some(&disp), |_, _| 1.0);

        // This region contains later white-side stamps but excludes the first
        // black-side point at x=6.4. It cannot resolve the stable reference,
        // so those stamps intentionally use their own available local samples.
        let mut region = frame(64, 16);
        region.origin = (40.0, 0.0);
        region.buf_w = 20;
        let region_disp = slice_disp(&disp, 64, 40, 0, 20, 16);
        let sub = rasterize_with_range(&mask, &region, Some(&region_disp), |_, _| 1.0);

        assert_eq!(
            at(&full, 64, 50, 8),
            0.0,
            "the full render holds the first-point black reference"
        );
        assert!(
            at(&sub, 20, 10, 8) > 0.9,
            "a region lacking pointer-down falls back to its local white stamp reference"
        );
    }

    #[test]
    fn auto_mask_weight_rolls_off_across_the_tolerance_band() {
        assert_eq!(
            auto_mask_weight([0.4, 0.4, 0.4], [0.4, 0.4, 0.4]),
            1.0,
            "identical colors are full strength"
        );
        assert_eq!(
            auto_mask_weight([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            0.0,
            "black vs. white is zero strength"
        );

        // A ramp of increasing gray-level distance from a fixed black
        // reference is monotonically non-increasing.
        let reference = [0.0, 0.0, 0.0];
        let mut prev = f32::MAX;
        for i in 0..=20 {
            let v = i as f32 / 20.0;
            let w = auto_mask_weight([v, v, v], reference);
            assert!(w <= prev + 1e-6, "weight rose at v={v}: {w} > {prev}");
            prev = w;
        }

        // A distance just inside AUTO_MASK_INNER still paints at full
        // strength (a gray value `v` away from black has distance exactly
        // `v`, since the three-channel normalization cancels for a gray
        // ramp).
        let just_inside = AUTO_MASK_INNER - 0.01;
        assert_eq!(
            auto_mask_weight([just_inside, just_inside, just_inside], reference),
            1.0,
            "just inside the inner band should be full strength"
        );
    }

    /// The #270 fix itself: an anchored component's working-grid coverage is a
    /// pure function of its anchor — the *current* crop cannot move, stretch,
    /// or squash it.
    #[test]
    fn anchored_coverage_ignores_the_current_crop() {
        let mut mask = brush_mask(vec![dot([0.5, 0.5], 0.1, 0.0, 1.0, 1.0)]);
        mask.components[0].anchor = Some(Crop::default());
        let baseline = rasterize_coverage(&mask, &frame(60, 40));
        for crop in [
            Crop {
                x: 0.25,
                y: 0.1,
                width: 0.5,
                height: 0.8,
                angle: 0.0,
            },
            Crop {
                x: 0.1,
                y: 0.2,
                width: 0.7,
                height: 0.4, // aspect-changing: would distort un-anchored discs
                angle: 12.0,
            },
        ] {
            let mut f = frame(60, 40);
            f.crop = crop;
            assert_eq!(
                rasterize_coverage(&mask, &f),
                baseline,
                "current crop {crop:?} moved an anchored mask"
            );
        }
    }

    /// Legacy fallback: an un-anchored component still reads its coordinates
    /// in the frame of the current crop, exactly as before anchors existed.
    #[test]
    fn unanchored_component_falls_back_to_the_frame_crop() {
        let anchor = Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        };
        let unanchored = brush_mask(vec![dot([0.5, 0.5], 0.1, 0.0, 1.0, 1.0)]);
        let mut anchored = unanchored.clone();
        anchored.components[0].anchor = Some(anchor);
        let mut f = frame(60, 40);
        f.crop = anchor;
        assert_eq!(
            rasterize_coverage(&unanchored, &f),
            rasterize_coverage(&anchored, &f),
            "None anchor must mean 'the frame's current crop'"
        );
    }

    /// Overlay (`Final`) space: a component anchored to the full frame lands
    /// on the same image content when a narrower view crop is displayed — and
    /// a disc stays a disc even when the view's aspect differs wildly.
    #[test]
    fn overlay_maps_anchored_components_through_the_view_crop() {
        // Photo 100x100; disc anchored full-frame at content center (50, 50),
        // radius 0.1 * 100 = 10 px.
        let mut mask = brush_mask(vec![dot([0.5, 0.5], 0.1, 0.0, 1.0, 1.0)]);
        mask.components[0].anchor = Some(Crop::default());
        // View = left half: the disc's center sits on the view's right edge.
        let view = Crop {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        };
        let cov = coverage_in_frame(&mask, 50, 100, (100, 100), view);
        assert!(
            at(&cov, 50, 49, 50) > 0.99,
            "content at the view's right edge is covered"
        );
        assert_eq!(at(&cov, 50, 0, 50), 0.0, "view's left edge is clear");
        // Circularity: the grid (50x100) matches the view's pixel extent, so
        // the 10 px radius reads 10 grid px along both axes.
        assert!(at(&cov, 50, 49, 58) > 0.0, "inside the disc vertically");
        assert_eq!(at(&cov, 50, 49, 62), 0.0, "outside the disc vertically");
        // View = the anchor: the mapping degenerates to the identity, so the
        // disc paints through at its own content center. (Not `argmax`: this
        // is a hard, unfeathered disc, so its interior is a plateau of tied
        // maxima — `argmax`'s first-in-row-major tie-break would land on the
        // disc's top edge, not its center.)
        let identity = coverage_in_frame(&mask, 100, 100, (100, 100), Crop::default());
        assert!(
            at(&identity, 100, 50, 50) > 0.99,
            "identity view must paint through at the anchor's disc center"
        );
    }

    /// AC2 (#270), stated literally: an anchored radial's covered region must
    /// stay circular in image content no matter how the *current* crop
    /// distorts the displayed aspect ratio.
    #[test]
    fn aspect_changing_crop_leaves_a_radial_mask_circular() {
        let mut mask = Mask::from_geometry(MaskGeometry::Radial {
            center: [0.5, 0.5],
            radius: [0.2, 0.2],
            feather: 0.0,
            angle: 0.0,
        });
        mask.components[0].anchor = Some(Crop::default());
        let mut f = frame(100, 100); // square oriented frame
        f.crop = Crop {
            x: 0.0,
            y: 0.3,
            width: 1.0,
            height: 0.2, // wildly aspect-changing current crop
            angle: 0.0,
        };
        let cov = rasterize_coverage(&mask, &f);

        // Horizontal extent through the row at the disc's center, vertical
        // extent through the column at the disc's center: equal within one
        // pixel means the disc is still a circle, not an ellipse.
        let row: Vec<f32> = (0..100).map(|x| at(&cov, 100, x, 50)).collect();
        let col: Vec<f32> = (0..100).map(|y| at(&cov, 100, 50, y)).collect();
        let extent = |line: &[f32]| -> usize {
            let first = line
                .iter()
                .position(|&v| v > 0.5)
                .expect("row must intersect the disc");
            let last = line.iter().rposition(|&v| v > 0.5).unwrap();
            last - first
        };
        let (h_extent, v_extent) = (extent(&row), extent(&col));
        assert!(
            (h_extent as i32 - v_extent as i32).abs() <= 1,
            "radial distorted by the current crop: horizontal extent {h_extent}, vertical extent {v_extent}"
        );
    }

    /// The geometry kind the issue flagged as needing special handling: a
    /// baked raster's grid spans its anchor's final frame (D2), so an
    /// anchored `Raster` component must land on the same working-grid
    /// content no matter what the *current* crop is.
    #[test]
    fn anchored_raster_lands_on_the_same_content_after_a_crop_change() {
        let (grid_w, grid_h) = (20usize, 20usize);
        let mut grid = vec![0.0f32; grid_w * grid_h];
        grid[7 * grid_w + 14] = 1.0; // a distinctive off-center blob
        let mut mask = raster_mask(grid_w as u32, grid_h as u32, &grid);
        mask.components[0].anchor = Some(Crop::default());

        let baseline = rasterize_coverage(&mask, &frame(60, 40));
        let baseline_peak = argmax(&baseline, 60);

        for crop in [
            Crop {
                x: 0.25,
                y: 0.1,
                width: 0.5,
                height: 0.8,
                angle: 0.0,
            },
            Crop {
                x: 0.1,
                y: 0.2,
                width: 0.7,
                height: 0.4, // aspect-changing
                angle: 12.0,
            },
        ] {
            let mut f = frame(60, 40);
            f.crop = crop;
            let cov = rasterize_coverage(&mask, &f);
            assert_eq!(
                argmax(&cov, 60),
                baseline_peak,
                "current crop {crop:?} moved the anchored raster's content"
            );
        }
    }

    /// AC3 (#270): a catalog written before anchors existed — masks and a
    /// non-default, straightened crop, no `"anchor"` key anywhere — must
    /// rasterize identically whether read directly (`anchor: None`, so it
    /// falls back to the frame's crop) or through the `from_json` back-fill
    /// (`anchor: Some(saved crop)`), because both resolve to exactly the same
    /// crop. The JSON is written by hand so it cannot drift with the
    /// serializer.
    #[test]
    fn legacy_json_renders_bit_identically_at_its_saved_crop() {
        use crate::develop::DevelopSettings;

        const LEGACY_JSON: &str = r#"{
            "version": 1,
            "white_balance": {"mode": "as_shot"},
            "exposure": 0.0,
            "contrast": 0.0,
            "highlights": 0.0,
            "shadows": 0.0,
            "whites": 0.0,
            "blacks": 0.0,
            "vibrance": 0.0,
            "saturation": 0.0,
            "crop": {"x": 0.1, "y": 0.05, "width": 0.6, "height": 0.5, "angle": 8.0},
            "orientation": null,
            "masks": [
                {
                    "components": [{"geometry": {"type": "brush", "strokes": [
                        {"points": [{"pos": [0.3, 0.4], "pressure": 1.0}],
                         "size": 0.1, "feather": 0.3, "flow": 1.0, "density": 1.0, "erase": false}
                    ]}}],
                    "adjustments": {"exposure": 1.0}
                },
                {
                    "components": [{"geometry": {"type": "radial", "center": [0.6, 0.5],
                        "radius": [0.2, 0.15], "feather": 0.4}}],
                    "adjustments": {"contrast": 20.0}
                }
            ]
        }"#;
        assert!(
            !LEGACY_JSON.contains("anchor"),
            "fixture must be genuinely legacy-shaped"
        );

        let direct: DevelopSettings = serde_json::from_str(LEGACY_JSON).unwrap();
        assert!(
            direct
                .masks
                .iter()
                .all(|m| m.components.iter().all(|c| c.anchor.is_none())),
            "direct parse must not have anchors"
        );
        let migrated = DevelopSettings::from_json(LEGACY_JSON).unwrap();
        let saved_crop = migrated.crop.unwrap();
        assert!(
            migrated
                .masks
                .iter()
                .all(|m| m.components.iter().all(|c| c.anchor == Some(saved_crop))),
            "from_json must back-fill every component to the saved crop"
        );

        let mut f = frame(80, 60);
        f.crop = saved_crop;
        for (d, m) in direct.masks.iter().zip(migrated.masks.iter()) {
            assert_eq!(
                rasterize_coverage(d, &f),
                rasterize_coverage(m, &f),
                "legacy render must match the back-filled render exactly"
            );
        }
    }
}
