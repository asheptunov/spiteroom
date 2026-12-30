//! histogram/comparison view enums, before/after state, preview frame and crop-edit state
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// Develop histogram display mode.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HistogramView {
    /// Perceptual luminance only.
    Luma,
    /// Overlaid R/G/B channels.
    #[default]
    Rgb,
}

/// Which comparison shell is active. The shell is intentionally separate from
/// the image roles, so later culling views can reuse wipe/split with A/B assets.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum ComparisonShell {
    #[default]
    Single,
    Wipe,
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DisplayImage {
    After,
    Before,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct BeforeAfter {
    pub(crate) shell: ComparisonShell,
    /// New UI Overlay can show After while comparison still owns clicks.
    pub(crate) overlay: bool,
    pub(crate) toggled_before: bool,
    pub(crate) holding_before: bool,
    pub(crate) wipe: f32,
}

impl Default for BeforeAfter {
    fn default() -> Self {
        Self {
            shell: ComparisonShell::Single,
            overlay: false,
            toggled_before: false,
            holding_before: false,
            wipe: 0.5,
        }
    }
}

pub(crate) struct PreviewFrame<'a> {
    pub(crate) full: egui::Vec2,
    pub(crate) after_tex: &'a egui::TextureHandle,
    pub(crate) before_tex: Option<egui::TextureHandle>,
    pub(crate) compare: BeforeAfter,
    /// Which shown render the clipping overlay should classify: the identity
    /// (`asset`, `version`, `path`) that [`LivePreview::rgba_for`] resolves to
    /// a buffer, not the buffer itself. `None` when no overlay is visible this
    /// frame, so the painter does no clipping work at all.
    ///
    /// This used to carry the RGBA bytes **owned**: the painter needs
    /// `&mut self` while `rgba_for` borrows the preview immutably, so ~7 MB
    /// was cloned every frame the overlay was up purely to break that alias.
    /// It is an identity now because [`PreviewState::clip_split`] can hand the
    /// painter the borrowed buffer and `&mut` of the overlay cache as one
    /// disjoint pair, which is what the clone was standing in for.
    pub(crate) clip_source: Option<(AssetId, DevelopVersionId, &'a Path)>,
    /// `LivePreview::shown_generation`, matching `clip_source` — the clip
    /// overlay cache's invalidation key (rebuild when this changes).
    pub(crate) clip_generation: u64,
}

impl BeforeAfter {
    pub(crate) fn display(self) -> DisplayImage {
        if self.holding_before || self.toggled_before {
            DisplayImage::Before
        } else {
            DisplayImage::After
        }
    }

    pub(crate) fn needs_before(self) -> bool {
        self.display() == DisplayImage::Before || self.shell != ComparisonShell::Single
    }

    pub(crate) fn set_shell(&mut self, shell: ComparisonShell) {
        self.shell = shell;
        self.overlay = false;
        if shell != ComparisonShell::Single {
            self.toggled_before = false;
        }
    }
}

/// In-progress crop-mode state. Holds the rectangle and straighten angle
/// being edited (a full [`Crop`]) and what gesture the current pointer drag
/// is performing. Edits write through to `working.crop` as they settle (see
/// [`RpeApp::write_through_crop`]), so undo/redo works live inside the mode;
/// Esc reverts to `entered`.
pub(crate) struct CropEdit {
    pub(crate) crop: Crop,
    /// `working.crop` when the mode was entered — what Esc reverts to.
    pub(crate) entered: Option<Crop>,
    pub(crate) active: Option<CropDrag>,
    /// Selected aspect ratio. Only constrains resizing while `locked`; kept
    /// around when unlocked so the padlock can re-apply the last choice.
    pub(crate) ratio: crop::AspectRatio,
    /// Whether resize handles are constrained to `ratio` (Lightroom's padlock);
    /// `false` is free-form. Free-form is the absence of a lock, not a ratio.
    pub(crate) locked: bool,
    /// Pixel aspect (w/h) of the on-screen preview, refreshed each frame by the
    /// central panel. Cached here so the sidebar ratio controls — which run
    /// before the image is laid out — can convert a pixel ratio to the
    /// normalized rect ratio without the image rect in hand.
    pub(crate) img_aspect: f32,
}

impl CropEdit {
    /// Snap the rect to the active `ratio` (center-held, shrink-to-fit) using
    /// the cached preview aspect. Called whenever a lock engages or the ratio
    /// changes while locked.
    pub(crate) fn snap_to_ratio(&mut self) {
        self.crop = crop::fit_ratio(self.crop, self.ratio.normalized(self.img_aspect));
        self.refit_angle();
    }

    /// Re-fit the rect to its straighten angle after a reshape that doesn't
    /// know about rotation (ratio snap / flip), keeping the rotated footprint
    /// inside the image. A no-op when level.
    pub(crate) fn refit_angle(&mut self) {
        if self.crop.angle != 0.0 {
            self.crop = crop::fit_angle(self.crop, self.crop.angle, self.img_aspect);
        }
    }
}

/// The gesture an in-progress crop-mode pointer drag is performing.
#[derive(Clone, Copy)]
pub(crate) enum CropDrag {
    /// Reshaping or moving the rect via one of the nine handles.
    Resize {
        handle: crop::Handle,
        /// Normalized w/h ratio the Shift constraint is holding, captured the
        /// frame the modifier went down and held until it comes back up;
        /// `None` while it is not held. Snapshotted rather than recomputed
        /// each frame so the ratio does not drift with the drag — recomputing
        /// would make the constraint a no-op ratchet.
        ///
        /// Releasing clears it, so freeform resumes from the (already
        /// ratio-true) current rect with no jump. Pressing again within the
        /// same drag therefore latches the crop's *new* ratio, not the
        /// original one: each press means "hold what I have now."
        shift_k: Option<f32>,
    },
    /// Corner-anchor rotation: the straighten angle follows the pointer's
    /// sweep about the crop center. `base` is the state at drag start; each
    /// frame re-fits from it, so sweeping back toward level grows the rect
    /// back instead of ratcheting it smaller.
    Rotate { base: Crop, start_ptr: f32 },
    /// Ruler straighten: a line dragged along something that should be
    /// horizontal or vertical; on release the angle turns to match.
    Ruler {
        start: egui::Pos2,
        current: egui::Pos2,
    },
    /// Panning the (possibly zoomed-in) view: a press that hit neither a
    /// handle, the move-anchor, nor a rotate zone. Disambiguates "drag the
    /// crop rect" (via the center move-anchor) from "pan the view".
    Pan,
}
