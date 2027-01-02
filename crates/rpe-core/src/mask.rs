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
//! `disp` is `None`, Auto Mask remains inert. Bounded viewport renders instead
//! supply exact first-point samples from the whole working grid.

use crate::develop::{BrushStroke, CombineOp, Crop, Mask, MaskComponent, MaskGeometry};
use crate::metadata::Orientation;
use crate::render::smoothstep;
use crate::{DevelopSettings, ProcessVersion, V2Minor};
use std::collections::BTreeMap;
mod brush;
pub(crate) use brush::reference_points;
use brush::stamp_stroke;
#[cfg(test)]
use brush::{auto_mask_weight, AUTO_MASK_INNER};

pub(crate) type ReferenceSamples = BTreeMap<(usize, usize), [f32; 3]>;

/// Pre-local RGB and, for bounded viewports, resolved whole-grid samples.
#[derive(Clone, Copy)]
pub(crate) struct MaskPixels<'a> {
    pub disp: &'a [[f32; 3]],
    pub references: Option<&'a ReferenceSamples>,
}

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
    rasterize_with_references(
        mask,
        frame,
        disp.map(|disp| MaskPixels {
            disp,
            references: None,
        }),
        range_gate,
    )
}

pub(crate) fn rasterize_with_references(
    mask: &Mask,
    frame: &CoverageFrame,
    pixels: Option<MaskPixels<'_>>,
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
        let mut c = geometry_coverage(&comp.geometry, comp_frame, pixels);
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
    pixels: Option<MaskPixels<'_>>,
) -> Vec<f32> {
    let mut cov = vec![0.0f32; frame.buf_w * frame.buf_h];
    match geometry {
        MaskGeometry::Brush { strokes } => {
            for stroke in strokes {
                stamp_stroke(&mut cov, stroke, frame, pixels);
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

#[cfg(test)]
#[path = "mask_tests.rs"]
mod tests;
