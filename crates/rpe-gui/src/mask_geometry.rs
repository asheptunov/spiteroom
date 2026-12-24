//! mask geometry math, handle layout, geometry/op labels and edit-history buffer
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// An empty brush geometry (strokes accumulate as painted) — the "Add: Brush"
/// default and the scaffold a lazily-created mask starts from.
pub(crate) fn empty_brush_geometry() -> MaskGeometry {
    MaskGeometry::Brush {
        strokes: Vec::new(),
    }
}

/// A centered linear gradient, a vertical band across the middle third of the
/// frame — a sensible starting point the user then drags into place.
pub(crate) fn default_linear_geometry() -> MaskGeometry {
    MaskGeometry::Linear {
        start: [0.5, 0.35],
        end: [0.5, 0.65],
    }
}

/// A centered radial gradient covering the middle of the frame, feathered.
pub(crate) fn default_radial_geometry() -> MaskGeometry {
    MaskGeometry::Radial {
        center: [0.5, 0.5],
        radius: [0.3, 0.3],
        feather: 0.5,
        angle: 0.0,
    }
}

/// A centered rectangle covering the middle half of the frame — the starting
/// box for "Intersect with → Rectangle" (constrain a mask to a region), which
/// the user then drags by its corners.
pub(crate) fn default_rect_geometry() -> MaskGeometry {
    MaskGeometry::Rect {
        min: [0.25, 0.25],
        max: [0.75, 0.75],
        feather: 0.0,
    }
}

/// Rotate a normalized-frame offset counter-clockwise by `angle` degrees — the
/// forward rotation `R(θ)` whose inverse the core's radial fill applies to the
/// sample point (`crates/rpe-core/src/mask.rs`). Used to place the rotated
/// ellipse's edge/rotate handles and draw its outline so the GUI matches the
/// coverage exactly.
pub(crate) fn rotate_uv(offset: [f32; 2], angle: f32) -> [f32; 2] {
    let (sin, cos) = angle.to_radians().sin_cos();
    [
        cos * offset[0] - sin * offset[1],
        sin * offset[0] + cos * offset[1],
    ]
}

/// Radius-fraction gap between a radial's `ry` edge and its rotation handle, in
/// normalized-frame units.
pub(crate) const RADIAL_ROTATE_GAP: f32 = 0.08;

/// The radial's ellipse-normalized distance of `uv` from `center` (0 = center,
/// 1 = the outer edge), mirroring `rpe_core::mask::fill_radial`'s falloff
/// test. Used both to hit-test "is this point inside the ellipse" (for body
/// dragging) and to derive `feather` from a dropped feather-handle position.
pub(crate) fn radial_ellipse_distance(
    uv: [f32; 2],
    center: [f32; 2],
    radius: [f32; 2],
    angle: f32,
) -> f32 {
    let (rx, ry) = (radius[0].max(1e-6), radius[1].max(1e-6));
    let dx = uv[0] - center[0];
    let dy = uv[1] - center[1];
    let (sin, cos) = angle.to_radians().sin_cos();
    let rot_x = cos * dx + sin * dy;
    let rot_y = -sin * dx + cos * dy;
    let (nx, ny) = (rot_x / rx, rot_y / ry);
    (nx * nx + ny * ny).sqrt()
}

/// The `feather` value (0..=1) such that the falloff's inner boundary passes
/// through `uv` — dropping the feather handle at `uv` sets feather directly
/// from its ellipse-normalized distance from center, so it can land anywhere,
/// not just back on the ring it started from.
pub(crate) fn radial_feather_at(
    uv: [f32; 2],
    center: [f32; 2],
    radius: [f32; 2],
    angle: f32,
) -> f32 {
    (1.0 - radial_ellipse_distance(uv, center, radius, angle)).clamp(0.0, 1.0)
}

/// `geometry`'s `center` if it is a [`MaskGeometry::Radial`] and `uv` falls
/// inside its ellipse (including the feathered ring, so a click anywhere the
/// mask visibly paints grabs the body) — the origin a body-move drag
/// translates from. `None` for any other geometry or an outside click; linear
/// and rect masks move only via their named handles, since they have no
/// bounded "inside" a click could land in.
pub(crate) fn radial_body_origin(geometry: &MaskGeometry, uv: [f32; 2]) -> Option<[f32; 2]> {
    match geometry {
        MaskGeometry::Radial {
            center,
            radius,
            angle,
            ..
        } if radial_ellipse_distance(uv, *center, *radius, *angle) <= 1.0 => Some(*center),
        _ => None,
    }
}

/// The draggable handles of a gradient geometry, as `(handle, uv)` pairs in
/// normalized final-frame coords. Empty for a brush (painted, not handle-driven).
pub(crate) fn mask_handles(geometry: &MaskGeometry) -> Vec<(MaskHandle, [f32; 2])> {
    match geometry {
        // Painted/baked coverage: no handles to drag.
        MaskGeometry::Brush { .. } | MaskGeometry::Raster { .. } => Vec::new(),
        MaskGeometry::Linear { start, end } => {
            vec![
                (MaskHandle::LinearStart, *start),
                (MaskHandle::LinearEnd, *end),
                (
                    MaskHandle::LinearMove,
                    [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5],
                ),
            ]
        }
        MaskGeometry::Radial {
            center,
            radius,
            angle,
            feather,
        } => {
            // Edge/rotate handles ride the rotated ellipse frame, so they track
            // the tilt (`angle` CCW). The rotate handle sits just past the ry
            // edge along the ellipse's own y-axis.
            let at = |off: [f32; 2]| {
                let r = rotate_uv(off, *angle);
                [center[0] + r[0], center[1] + r[1]]
            };
            // The feather handle rests on the diagonal at the falloff's inner
            // radius (`1 - feather` of the way out), so it visibly slides
            // toward the edge as feather shrinks to 0.
            let inner = 1.0 - feather.clamp(0.0, 1.0);
            let diag = std::f32::consts::FRAC_1_SQRT_2;
            vec![
                (MaskHandle::RadialCenter, *center),
                (MaskHandle::RadialEdgeX, at([radius[0], 0.0])),
                (MaskHandle::RadialEdgeY, at([0.0, radius[1]])),
                (
                    MaskHandle::RadialRotate,
                    at([0.0, -(radius[1] + RADIAL_ROTATE_GAP)]),
                ),
                (
                    MaskHandle::RadialFeather,
                    at([radius[0] * inner * diag, radius[1] * inner * diag]),
                ),
            ]
        }
        // Two opposite corners; dragging either moves/resizes the box.
        MaskGeometry::Rect { min, max, .. } => {
            vec![(MaskHandle::RectMin, *min), (MaskHandle::RectMax, *max)]
        }
    }
}

/// A short, human label for a mask's geometry type, for the mask list.
pub(crate) fn geometry_label(geometry: &MaskGeometry) -> &'static str {
    match geometry {
        MaskGeometry::Brush { .. } => "Brush",
        MaskGeometry::Linear { .. } => "Linear",
        MaskGeometry::Radial { .. } => "Radial",
        MaskGeometry::Rect { .. } => "Rectangle",
        // Rasters are named for the AI selection that baked them, not the
        // storage format. Catalogs written before #236 carry no source, and the
        // only selection that could have made them was Select Subject.
        MaskGeometry::Raster { source, .. } => match source {
            Some(s) => s.label(),
            None => "Subject",
        },
    }
}

/// A short label for a mask in the list: its first component's kind, plus a
/// count when it combines several.
pub(crate) fn mask_kind_label(mask: &Mask) -> String {
    if let Some(name) = &mask.name {
        return name.clone();
    }
    match mask.components.split_first() {
        None => "empty".into(),
        Some((first, [])) => geometry_label(&first.geometry).into(),
        Some((first, rest)) => format!("{} +{}", geometry_label(&first.geometry), rest.len()),
    }
}

/// The Lightroom-style label for a combine op.
pub(crate) fn combine_op_label(op: CombineOp) -> &'static str {
    match op {
        CombineOp::Add => "Add",
        CombineOp::Subtract => "Subtract",
        CombineOp::Intersect => "Intersect",
    }
}

/// The label for a range channel.
pub(crate) fn range_channel_label(channel: RangeChannel) -> &'static str {
    match channel {
        RangeChannel::Luminance => "Luminance",
        RangeChannel::Red => "Red",
        RangeChannel::Green => "Green",
        RangeChannel::Blue => "Blue",
    }
}

/// Map a screen point to a normalized coordinate of the displayed (cropped,
/// oriented) frame — the space brush strokes are stored in. `img_rect` is the
/// on-screen image rect (already under zoom/pan), so this inverts the same
/// mapping `zoom::image_rect` produced, and painting works at any zoom/pan.
/// Values outside `[0,1]` mean the pointer is off the image (allowed: a stroke
/// may spill past the frame edge, and the rasterizer bounds it).
pub(crate) fn img_uv(img_rect: egui::Rect, screen: egui::Pos2) -> [f32; 2] {
    [
        (screen.x - img_rect.left()) / img_rect.width().max(1.0),
        (screen.y - img_rect.top()) / img_rect.height().max(1.0),
    ]
}

/// The photo's whole oriented frame in preview pixels, inferred from the
/// displayed (view-cropped) frame `full` (#270). Only the *ratio* matters to
/// the mask mapping below — both the anchor and view crops divide the same
/// oriented frame — so a preview-scale value is exact for this purpose; the
/// GUI has no need (and no cheap way) to know the sensor's true dimensions.
/// Self-consistent by construction: `view.final_dims(ow, oh) == (full.x,
/// full.y)`. Callers pass `img_rect.size()` for `full`: it is a uniform
/// scale of the true preview `full` size (`zoom::image_rect` never distorts
/// aspect ratio), so it carries the identical ratio.
pub(crate) fn oriented_from_view(full: egui::Vec2, view: Crop) -> (f32, f32) {
    (
        full.x / view.width.max(1e-6),
        full.y / view.height.max(1e-6),
    )
}

/// Pan delta for a middle-button drag over the preview: the frame's pointer
/// `delta` while the middle button is held and the pointer is within `area`,
/// otherwise zero. Middle-drag pans in every mode (see [`RpeApp::preview_image`])
/// — including while crop/masking owns the primary pointer — so it never paints
/// a stroke. A fixed navigation gesture, intentionally not rebindable.
pub(crate) fn middle_drag_delta(
    middle_down: bool,
    pointer: Option<egui::Pos2>,
    area: egui::Rect,
    delta: egui::Vec2,
) -> egui::Vec2 {
    if middle_down && pointer.is_some_and(|p| area.contains(p)) {
        delta
    } else {
        egui::Vec2::ZERO
    }
}

/// Peak alpha of the red coverage tint at full coverage (Lightroom-ish 50%).
pub(crate) const OVERLAY_ALPHA: f32 = 0.5;
/// Clip-overlay flash rate when `Settings.clip_overlay_flash` is enabled.
pub(crate) const CLIP_FLASH_RATE_HZ: f32 = 1.5;

/// Minimum normalized move between successive stroke samples, so a still
/// pointer held down doesn't bloat the stroke with duplicate points.
pub(crate) const MIN_STROKE_STEP: f32 = 0.002;

/// A crop-ratio control action, collected from the sidebar widgets and applied
/// after the layout closure so the nested combo box needn't borrow `self`.
pub(crate) enum RatioAction {
    Unlock,
    ToggleLock,
    Set(crop::AspectRatio),
    Flip,
}

/// In-memory undo/redo of develop adjustments for the active asset+version. A
/// continuous slider drag coalesces into a single step: a snapshot is only
/// taken when the edit *settles* (no pointer button held), so one drag isn't
/// 100 undo steps. Reset whenever the active asset OR the active Develop
/// version changes (#276) — an undo issued right after switching versions
/// must never undo the *other* version's last change.
pub(crate) struct EditHistory {
    /// The asset this history tracks (guards against applying it cross-asset).
    pub(crate) asset: Option<AssetId>,
    /// The Develop version this history tracks (guards against applying it
    /// cross-version after a version switch/create/delete, #276).
    pub(crate) version: Option<DevelopVersionId>,
    /// The last settled state — what the next edit is diffed against.
    pub(crate) settled: DevelopSettings,
    /// Each with the time order of its change, shared with library changes
    /// (see [`crate::timeline`]).
    pub(crate) undo: Vec<(u64, DevelopSettings)>,
    pub(crate) redo: Vec<(u64, DevelopSettings)>,
    /// Keyboard changes to one slider that are not saved yet.
    pub(crate) run: Option<crate::slider_run::Run>,
    /// Explicit action classification wins over Auto until the edit settles.
    pub(crate) pending_action: DevelopAction,
}

impl Default for EditHistory {
    fn default() -> Self {
        Self {
            asset: None,
            version: None,
            settled: DevelopSettings::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            run: None,
            pending_action: DevelopAction::Auto,
        }
    }
}
