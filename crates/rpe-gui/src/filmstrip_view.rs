//! The Develop filmstrip strip's own view state (#395).
//!
//! Split out of [`crate::preview_state::PreviewState`] rather than left as
//! four more fields there: these are the strip's *chrome* — how tall it is,
//! whether it is hidden by fullscreen, where it last scrolled, and the residual
//! wheel motion its scrub accumulates — none of which the preview painter or
//! the clipping overlay ever reads. Keeping them together means the "am I
//! showing a filmstrip at all, and how big" question has one answer to consult.

use rpe_catalog::AssetId;

/// Filmstrip chrome: size, fullscreen, scroll anchor and wheel residue.
#[derive(Default)]
pub struct FilmstripView {
    /// The asset the filmstrip last auto-scrolled into view, so a change of
    /// active photo scrolls once instead of pinning the strip every frame.
    scrolled: Option<AssetId>,
    /// Develop: when true, hide the filmstrip and controls sidebar and show
    /// only the image (distraction-free). Toggled with `F`, exited with `Esc`.
    fullscreen: bool,
    /// Live height (px) of the Develop filmstrip panel, updated from the
    /// panel's actual rect every frame it's shown (#323). Session-only: a
    /// plain field, not on-disk settings — general layout persistence is
    /// #27's to own. Skipping the panel in fullscreen leaves this untouched,
    /// so leaving fullscreen restores the last chosen height rather than
    /// resetting it.
    height: f32,
    /// Residual point-based wheel motion toward the next photo, kept so high-
    /// resolution scroll devices scrub one image at a time without overshoot.
    wheel_points: f32,
    /// Whether the active cell sat fully inside the viewport at the end of the
    /// last frame — i.e. the scroll-into-view animation has finished. Read on
    /// the next frame to decide whether to spend the thumbnail decode budget:
    /// mid-animation the budget would go on cells the strip is scrolling past
    /// and will never show (#427).
    active_settled: bool,
}

impl FilmstripView {
    /// A strip at `height` px, not scrolled and not fullscreen.
    pub fn new(height: f32) -> Self {
        Self {
            height,
            ..Self::default()
        }
    }

    pub fn scrolled(&self) -> Option<AssetId> {
        self.scrolled
    }

    pub fn set_scrolled(&mut self, id: Option<AssetId>) {
        self.scrolled = id;
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn set_height(&mut self, height: f32) {
        self.height = height;
    }

    pub fn fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.fullscreen = on;
    }

    pub fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
    }

    /// Residual point-based wheel motion toward the next photo, for the
    /// one-image-at-a-time scrub.
    pub fn wheel_points_mut(&mut self) -> &mut f32 {
        &mut self.wheel_points
    }

    pub fn reset_wheel_points(&mut self) {
        self.wheel_points = 0.0;
    }

    /// Whether the active cell had settled in view as of the last frame.
    pub fn active_settled(&self) -> bool {
        self.active_settled
    }

    pub fn set_active_settled(&mut self, settled: bool) {
        self.active_settled = settled;
    }
}
