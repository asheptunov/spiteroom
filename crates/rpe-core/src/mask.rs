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
use crate::{DevelopSettings, ProcessVersion, V2Minor};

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
    pub smooth_gradient: bool,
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
            ..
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

/// Both the sensor raster and the geometry-only UI preview use the edit's version.
pub(crate) fn smooth_gradient(edit: &DevelopSettings) -> bool {
    edit.process_version == ProcessVersion::V2 && edit.v2_minor == V2Minor::V2_2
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
            cov[iy * frame.buf_w + ix] = if frame.smooth_gradient {
                smoothstep(0., 1., t)
            } else {
                t.clamp(0.0, 1.0)
            };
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
/// into the overlay tint. This versionless API keeps the original straight
/// gradient ramp. For an edit's overlay use [coverage_for_edit].
pub fn coverage_in_frame(
    mask: &Mask,
    width: usize,
    height: usize,
    oriented: (usize, usize),
    view: Crop,
) -> Vec<f32> {
    frame_coverage(mask, width, height, oriented, view, false)
}

/// Like [coverage_in_frame], using the crop and gradient fade of this edit.
pub fn coverage_for_edit(
    mask: &Mask,
    width: usize,
    height: usize,
    oriented: (usize, usize),
    edit: &DevelopSettings,
) -> Vec<f32> {
    frame_coverage(
        mask,
        width,
        height,
        oriented,
        edit.crop.unwrap_or_default(),
        smooth_gradient(edit),
    )
}

fn frame_coverage(
    mask: &Mask,
    width: usize,
    height: usize,
    oriented: (usize, usize),
    view: Crop,
    smooth_gradient: bool,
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
        smooth_gradient,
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
#[path = "mask_tests.rs"]
mod tests;
