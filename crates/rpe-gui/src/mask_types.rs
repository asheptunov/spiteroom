//! compare-settings helpers, brush params, mask-edit state, overlay caches and action enums
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// The `DevelopSettings` representation of an edited crop rect: a full-frame,
/// unrotated rect collapses to `None` so it stays a render passthrough.
pub(crate) fn settings_crop(crop: Crop) -> Option<Crop> {
    (!crop.is_full_frame()).then_some(crop)
}

/// The develop recipe the before/after compare renders for the "before" view:
/// the working crop and orientation (so framing lines up) with every tonal and
/// color edit reset to the as-shot baseline.
pub(crate) fn before_compare_settings(working: &DevelopSettings) -> DevelopSettings {
    DevelopSettings {
        crop: working.crop,
        orientation: working.orientation,
        ..DevelopSettings::default()
    }
}

/// The Develop recipe shown by Mask mode's before preview: every global edit,
/// crop/orientation, and unrelated mask stays intact; only the active mask's
/// application is omitted. Returning `None` for a stale index keeps the normal
/// edited preview visible rather than accidentally comparing a different mask.
pub(crate) fn mask_before_compare_settings(
    working: &DevelopSettings,
    active_mask: usize,
) -> Option<DevelopSettings> {
    let mut before = working.clone();
    (active_mask < before.masks.len()).then(|| {
        before.masks.remove(active_mask);
        before
    })
}

/// On macOS the `trash` crate defaults to `DeleteMethod::Finder`, which drives
/// Finder over AppleScript (`osascript`) — ~330 ms per file in practice, so a
/// multi-file "Delete from Disk" freezes the UI for seconds and can even hit an
/// AppleEvent timeout (issue #166). Forcing `NsFileManager` (`trashItemAtURL`)
/// is a direct Foundation call, ~35× faster (~9 ms/file), needs no Finder
/// automation permission, and still lands the file in the Trash (recoverable).
pub(crate) fn move_to_trash(path: &Path) -> Result<(), trash::Error> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut ctx = trash::TrashContext::default();
        ctx.set_delete_method(DeleteMethod::NsFileManager);
        ctx.delete(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::delete(path)
    }
}

/// GUI recovery follows [`rpe_catalog::rescan`]'s path-availability rule while
/// honoring a previously persisted missing flag. Observing this does not write
/// the flag; only an explicit rescan reconciles catalog state.
pub(crate) fn effective_missing(asset: &Asset) -> bool {
    asset.missing || !asset.path.exists()
}

/// A folder row trusts persisted descendant counts, but only infers current
/// unavailability when the represented folder path itself is absent.
pub(crate) fn folder_recovery_available(folder: &rpe_catalog::FolderNode) -> bool {
    folder.contains_missing() || folder.path.as_deref().is_some_and(|path| !path.exists())
}

/// The current brush settings for a masking session — Lightroom's Size,
/// Feather, Flow, and Density, plus the erase toggle. Mirror [`BrushStroke`]'s
/// per-stroke fields; every stroke started while these are set carries a copy,
/// so re-tuning the brush only affects strokes painted afterward.
#[derive(Clone, Copy)]
pub(crate) struct BrushParams {
    /// Radius as a fraction of the cropped frame's long edge (see [`BrushStroke::size`]).
    pub(crate) size: f32,
    pub(crate) feather: f32,
    pub(crate) flow: f32,
    pub(crate) density: f32,
    pub(crate) erase: bool,
    /// Lightroom's "Auto Mask" (see [`BrushStroke::auto_mask`]).
    pub(crate) auto_mask: bool,
}

impl Default for BrushParams {
    fn default() -> Self {
        BrushParams {
            size: 0.12,
            feather: 0.5,
            flow: 0.5,
            density: 1.0,
            erase: false,
            auto_mask: false,
        }
    }
}

/// In-progress masking-mode state (Develop only). Strokes write through to
/// `working.masks[active]` as they're painted, so undo/redo and the live render
/// pick them up like any other edit; the mode is dropped when the active asset
/// changes (masks are per-photo). `M` toggles it.
pub(crate) struct MaskEdit {
    pub(crate) review: crate::ui_masking_list::MaskReview,
    /// Index into `working.masks`, or `None` if no mask is selected.
    pub(crate) active: Option<usize>,
    /// A fresh session can create its first brush mask on the preview. After
    /// deleting the final mask, the user must explicitly choose another.
    pub(crate) allow_lazy_brush: bool,
    pub(crate) placement: Option<MaskPlacement>,
    /// The live brush, carried across strokes for the session.
    pub(crate) brush: BrushParams,
    /// Whether a paint drag is in progress (so extends append to the current
    /// stroke rather than starting a new one).
    pub(crate) painting: bool,
    /// Tint painted pixels red to visualize coverage (Lightroom's mask overlay).
    pub(crate) show_overlay: bool,
    /// Sticky counterpart to the configurable hold-before action. This is
    /// session-only view state: it never enters [`DevelopSettings`] or History.
    pub(crate) preview_before: bool,
    /// Cached coverage-overlay texture, rebuilt only when the active mask value
    /// or the grid size changes — the `(strokes-hash, resolution)` cache key
    /// the issue calls for, realized as value-equality on the mask.
    pub(crate) overlay: Option<OverlayCache>,
    /// The gradient handle a pointer drag is moving, for Linear/Radial masks
    /// (`None` when not dragging one). Brush masks paint instead.
    pub(crate) handle_drag: Option<MaskHandle>,
    /// In-progress "grab anywhere inside a radial mask's body to move it"
    /// drag (`None` when not dragging one). Unlike a named handle — a small,
    /// precise target that's fine to snap under the cursor on grab — the body
    /// can be clicked anywhere inside a potentially large ellipse, so this
    /// remembers the click's offset from center and re-applies it each frame,
    /// translating by the exact pointer delta instead of jumping the ellipse
    /// to be centered under the cursor.
    pub(crate) body_drag: Option<BodyDrag>,
    /// Which component of the active mask the panel + preview edit (masks
    /// combine several components, Lightroom-style). Clamped to the mask's
    /// component count on use.
    pub(crate) active_component: usize,
}

pub(crate) struct MaskPlacement {
    pub(crate) geometry: MaskGeometry,
    pub(crate) start: Option<egui::Pos2>,
}

impl MaskEdit {
    pub(crate) fn accepts_preview_input(&self) -> bool {
        self.active.is_some() || self.allow_lazy_brush
    }
}

/// Anchor state for a mask-body move drag (see [`MaskEdit::body_drag`]):
/// the pointer's normalized-frame position and the geometry's own anchor
/// (e.g. a radial's `center`) at the moment the drag was grabbed.
#[derive(Clone, Copy)]
pub(crate) struct BodyDrag {
    pub(crate) anchor_uv: [f32; 2],
    pub(crate) origin: [f32; 2],
}

/// Geometry and screen pointer angle at the start of a radial rotation.
#[derive(Clone, Copy)]
pub(crate) struct RadialRotation {
    pub(crate) pointer_angle: f32,
    pub(crate) initial_stem: egui::Vec2,
    pub(crate) radius: [f32; 2],
    pub(crate) angle: f32,
}

/// A draggable handle on a gradient mask, in the develop preview.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MaskHandle {
    /// Linear gradient endpoints.
    LinearStart,
    LinearEnd,
    /// Rotate around the center from either side of a linear gradient.
    LinearRotate,
    /// Midpoint of the gradient line: dragging translates both endpoints
    /// together, preserving the gradient's direction and length — Lightroom's
    /// "move pin" for the graduated filter.
    LinearMove,
    /// Radial center (moves the ellipse), per-axis edge handles (resize), and a
    /// rotation handle off the ellipse edge (tilt).
    RadialCenter,
    RadialEdgeX,
    RadialEdgeY,
    RadialRotate,
    /// The feather boundary, a fixed diagonal point on the ring where the
    /// falloff begins (`1 - feather` of the way to the edge). Dragging it sets
    /// `feather` from the drop point's ellipse-normalized distance from
    /// center, so it can be dropped anywhere, not just back on the ring —
    /// Lightroom's draggable inner feather ellipse.
    RadialFeather,
    /// Rectangle: two opposite corners (drag either to move/resize the box).
    RectMin,
    RectMax,
}

/// A pixel-aware mask overlay matching one accepted live-preview generation.
pub(crate) struct OverlayCache {
    pub(crate) generation: u64,
    pub(crate) mask_index: usize,
    pub(crate) dims: (usize, usize),
    pub(crate) view: Crop,
    pub(crate) tex: egui::TextureHandle,
}

pub(crate) fn mask_overlay_image(coverage: &RenderedMaskCoverage) -> egui::ColorImage {
    let pixels = coverage
        .coverage
        .iter()
        .map(|&value| {
            let alpha = (value * OVERLAY_ALPHA).clamp(0.0, 1.0);
            egui::Color32::from_white_alpha((alpha * 255.0) as u8)
        })
        .collect();
    egui::ColorImage::new([coverage.width, coverage.height], pixels)
}

/// A rasterized clipping overlay, kept until the source buffer, visible ends,
/// or (while flashing) the flash phase change. Unlike `OverlayCache` this is
/// keyed by `LivePreview::shown_generation` rather than a value comparison —
/// there's no cheap equality check for a multi-megapixel RGBA buffer, so a
/// generation counter bumped on every new shown frame stands in for one.
pub(crate) struct ClipOverlayCache {
    pub(crate) generation: u64,
    pub(crate) modes: ClipModes,
    /// Discretized flash phase this was built for (`None` when flash is off);
    /// rebuilding once per discrete step, not continuously, keeps the flash
    /// from pinning the overlay texture upload to every frame.
    pub(crate) flash_step: Option<u32>,
    pub(crate) tex: egui::TextureHandle,
}

/// A masking-session control action, collected from the sidebar widgets and
/// applied after the layout closure so the widgets needn't borrow `self`.
pub(crate) enum MaskAction {
    Select(usize),
    Duplicate(usize),
    Add,
    AddGeometry(MaskGeometry),
    Delete,
    /// Move the mask at `.0` to index `.1` in `working.masks`, changing which
    /// mask paints on top where they overlap (the render applies masks in Vec
    /// order, later ones over earlier ones).
    Move(usize, usize),
}

/// A component-level action within the active mask, collected from the widgets
/// and applied after the layout closure.
pub(crate) enum ComponentAction {
    Select(usize),
    Duplicate,
    /// Add a geometry component with the given combine op — Lightroom's
    /// Add/Subtract/Intersect tool rows create the component with its op preset
    /// (issue #267) instead of adding as Add then flipping the Combine dropdown.
    Add(MaskGeometry, CombineOp),
    Delete,
}
