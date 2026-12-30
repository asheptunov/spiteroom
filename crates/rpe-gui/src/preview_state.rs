//! The Develop preview: the two render lanes, the view state that decides what
//! they show, and the clipping-overlay triggers layered on top (#395).
//!
//! Extracted from `RpeApp`, the last and largest of the #373 increments. Two
//! things beyond tidiness motivate the type:
//!
//! 1. **The ~7 MB per-frame RGBA clone is gone.** `preview_image` needed
//!    `&mut self` while `LivePreview::rgba_for` held `&self.preview`, so the
//!    preview buffer was cloned once per frame the clipping overlay was
//!    visible purely to break that alias. With the renderers and the overlay
//!    cache both owned here, the painter takes disjoint field borrows —
//!    `&self.preview` for the buffer, `&mut self.clip.cache` for the texture
//!    — and the buffer is passed as a `&[u8]`. See
//!    [`PreviewState::clip_split`].
//! 2. **The clipping triggers are one value, not seven loose bools.** Which
//!    ends show is derived by [`ClipOverlayState::resolve`] from the sticky,
//!    alt-drag and hold inputs, so a caller cannot set a trigger without the
//!    resolution seeing it. The transient/persistent split that
//!    `resolve_clip_visibility`'s doc comment describes is now enforced by the
//!    method surface: [`ClipOverlayState::clear_alt`] exists precisely because
//!    the alt inputs must not survive a frame the Basic panel didn't run.
//!
//! [`ClipOverlayState`] is a separate type rather than more fields here for a
//! concrete reason as well as a budget one: it is the only sub-cluster with a
//! real invariant (transient inputs are reset every frame, sticky ones are
//! not), and keeping it separate means the reset has one owner.

use std::path::Path;

use rpe_catalog::{AssetId, DevelopVersionId};

use crate::clip_overlay::ClipOverlayState;
use crate::develop_preview::LivePreview;
use crate::filmstrip_view::FilmstripView;
use crate::zoom::PreviewZoom;
use crate::{BeforeAfter, GradeBand, HistogramView};

/// The shown render's dimensions and RGBA bytes, borrowed — what the clipping
/// overlay classifies. `None` when no real render has landed yet.
pub type ClipSource<'a> = Option<(usize, usize, &'a [u8])>;

/// The Develop preview and everything that decides what it shows: the two
/// render lanes, zoom/pan, the before/after comparison shell, the clipping
/// overlay, and the small per-panel view toggles.
///
/// Fields are private; reads go through the accessors and writes through the
/// mutators, consistent with [`crate::library_browse::LibraryBrowse`] and
/// [`crate::develop_state::DevelopVersionState`].
#[derive(Default)]
pub struct PreviewState {
    /// Hold-to-hide is independent of which mask, if any, is being edited.
    pub(crate) mask_peek: Option<(usize, Option<usize>)>,
    /// Session-only Develop screen preferences. Never part of a photo recipe.
    pub(crate) screen: crate::ui_screen::Screen,
    /// Live-rendered develop preview (renders on a background thread).
    preview: LivePreview,
    /// Separate render lane for comparison views that need the unedited source.
    before_preview: LivePreview,
    pub(crate) agent_pair: Option<Box<crate::agent_requests::versions::View>>,
    /// View-only before/after comparison shell state.
    ///
    /// This stays a separate field rather than folding into [`crate::CanvasMode`]
    /// because its four members are not canvas-mode-owned state: `wipe` is a
    /// persistent slider preference that must survive a trip through Crop or
    /// Mask, and `holding_before` is a transient per-frame input poll that
    /// Mask mode deliberately *reuses* for its own before-preview (see
    /// [`crate::RpeApp::mask_before_preview_active`]). What #245 required be
    /// unrepresentable is the comparison *shell* coexisting with a canvas
    /// tool, and that is enforced structurally by [`crate::RpeApp::comparison`],
    /// the only reader: it returns a live shell exclusively in
    /// [`crate::CanvasMode::Edit`]/[`crate::CanvasMode::Versions`], so a stale
    /// `shell` or `toggled_before` left behind here cannot reach the renderer
    /// while a crop or mask session owns the canvas.
    before_after: BeforeAfter,
    pub(crate) versions: Option<crate::version_compare::Pair>,
    /// Develop preview zoom/pan — pure view state, never part of the edit.
    zoom: PreviewZoom,
    /// The highlight/shadow clipping overlay's triggers, resolution and cache.
    clip: ClipOverlayState,
    /// Which channels the develop histogram draws.
    hist_view: HistogramView,
    /// Color Grading wheel selected in the global or mask panel.
    grade_band: GradeBand,
    /// The Develop filmstrip's own chrome: height, fullscreen, scroll anchor
    /// and wheel residue. See [`FilmstripView`].
    filmstrip: FilmstripView,
    /// Show the sharpening edge-mask overlay instead of the photo this frame
    /// (the Masking slider is being dragged with the mask-preview modifier
    /// held). Recomputed by the develop panel every frame.
    sharpen_mask_view: bool,
}

impl PreviewState {
    /// A fresh preview with the default filmstrip height.
    pub fn new(filmstrip_height: f32) -> Self {
        let mut state = Self {
            filmstrip: FilmstripView::new(filmstrip_height),
            ..Self::default()
        };
        crate::develop_preview::enable_background(&mut state.preview);
        let gate = crate::develop_preview::denoise_gate(&state.preview);
        crate::develop_preview::set_denoise_gate(&mut state.before_preview, gate);
        state
    }

    // --- render lanes ---

    pub fn preview(&self) -> &LivePreview {
        &self.preview
    }

    pub fn preview_mut(&mut self) -> &mut LivePreview {
        &mut self.preview
    }

    pub fn before_preview(&self) -> &LivePreview {
        &self.before_preview
    }

    pub fn before_preview_mut(&mut self) -> &mut LivePreview {
        &mut self.before_preview
    }

    /// The shown RGBA buffer for `id`/`version`/`path` **borrowed**, paired
    /// with `&mut` of the clipping-overlay state, as one disjoint split.
    ///
    /// This is the method that deleted the ~7 MB per-frame clone. The preview
    /// painter mutates the overlay texture cache while reading the very buffer
    /// the overlay is classified from; splitting the two field borrows here
    /// proves to the borrow checker that they are disjoint, so the buffer no
    /// longer has to be copied out of `self.preview` to escape a whole-`self`
    /// borrow. The buffer is `None` while only the fallback embedded-JPEG
    /// texture is shown — there is nothing to classify then, and the caller
    /// skips the overlay for that frame.
    pub fn clip_split(
        &mut self,
        id: AssetId,
        version: DevelopVersionId,
        path: &Path,
    ) -> (ClipSource<'_>, &mut ClipOverlayState) {
        (self.preview.rgba_for(id, version, path), &mut self.clip)
    }

    // --- comparison shell ---

    pub fn before_after(&self) -> BeforeAfter {
        self.before_after
    }

    pub fn before_after_mut(&mut self) -> &mut BeforeAfter {
        &mut self.before_after
    }

    // --- zoom ---

    pub fn zoom(&self) -> &PreviewZoom {
        &self.zoom
    }

    pub fn zoom_mut(&mut self) -> &mut PreviewZoom {
        &mut self.zoom
    }

    // --- clipping overlay ---

    pub fn clip(&self) -> &ClipOverlayState {
        &self.clip
    }

    pub fn clip_mut(&mut self) -> &mut ClipOverlayState {
        &mut self.clip
    }

    // --- panel view toggles ---

    pub fn hist_view_mut(&mut self) -> &mut HistogramView {
        &mut self.hist_view
    }

    pub fn hist_view(&self) -> HistogramView {
        self.hist_view
    }

    pub fn grade_band_mut(&mut self) -> &mut GradeBand {
        &mut self.grade_band
    }

    pub fn sharpen_mask_view(&self) -> bool {
        self.sharpen_mask_view
    }

    pub fn set_sharpen_mask_view(&mut self, on: bool) {
        self.sharpen_mask_view = on;
    }

    // --- filmstrip ---

    pub fn filmstrip(&self) -> &FilmstripView {
        &self.filmstrip
    }

    pub fn filmstrip_mut(&mut self) -> &mut FilmstripView {
        &mut self.filmstrip
    }
}

#[cfg(test)]
#[path = "preview_state_tests.rs"]
mod preview_state_tests;
