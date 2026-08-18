//! The highlight/shadow clipping overlay: its triggers, this frame's resolved
//! visibility, and the rasterized texture cache (#395).
//!
//! Split out of [`crate::preview_state::PreviewState`] because it is the one
//! sub-cluster of preview state with a real invariant of its own: the
//! `sticky_*` pair persists across frames, while the `alt_*` pair and the
//! resolved `visible` tuple are recomputed every frame. A separate type gives
//! that reset one owner — see [`ClipOverlayState::clear_alt`] — instead of
//! leaving five loose bools on `RpeApp` for each caller to keep straight.
//!
//! This is also where the ~7 MB per-frame RGBA clone died: [`ClipOverlayState::draw`]
//! borrows the preview buffer as a `&[u8]` rather than owning a copy of it.
//! See [`crate::preview_state::PreviewState::clip_split`] for the disjoint
//! borrow that makes that possible.

use egui::load::SizedTexture;
use rpe_core::{clipping_overlay_rgba, ClipModes};

use crate::ClipOverlayCache;

/// Resolve this frame's clipping-overlay visibility per end from the current
/// triggers. `alt_high`/`alt_low`/`hold` are transient (recomputed every frame,
/// from the live Whites/Blacks/Exposure alt-drag state and the hold hotkey);
/// `sticky_high`/`sticky_low` are the only state that persists across frames
/// (the toggle hotkey and histogram triangle clicks). Extracted as a pure
/// function so the resolution logic is unit-testable without egui/App
/// scaffolding.
pub fn resolve_clip_visibility(
    alt_high: bool,
    alt_low: bool,
    hold: bool,
    sticky_high: bool,
    sticky_low: bool,
) -> (bool, bool) {
    let show_high = alt_high || hold || sticky_high;
    let show_low = alt_low || hold || sticky_low;
    (show_high, show_low)
}

/// The highlight/shadow clipping overlay: its triggers, this frame's resolved
/// visibility, and the rasterized texture cache.
///
/// The `sticky_*` pair is the only state here that survives a frame. The
/// `alt_*` pair and `visible` are recomputed every frame — see
/// [`Self::clear_alt`] for the one case where that recomputation is skipped
/// and must be forced.
#[derive(Default)]
pub struct ClipOverlayState {
    /// Sticky highlight clipping overlay (toggle hotkey / histogram top-right
    /// triangle). Persists across frames until toggled off; unlike the
    /// alt-drag/hold previews it isn't recomputed every frame.
    sticky_high: bool,
    /// Sticky shadow clipping overlay (toggle hotkey / histogram bottom-left
    /// triangle). See `sticky_high`.
    sticky_low: bool,
    /// This frame's Whites/Exposure alt-drag state, set by `develop_controls`'s
    /// Basic tone panel. Only meaningful while that panel actually ran (i.e.
    /// not in Develop fullscreen, where alt-dragging a hidden slider is
    /// impossible) - `develop_view` resets it to `false` on frames the panel
    /// is skipped, so a drag that was in progress when fullscreen was entered
    /// can't wedge the overlay on.
    alt_high: bool,
    /// This frame's Blacks/Exposure alt-drag state. See `alt_high`.
    alt_low: bool,
    /// This frame's resolved (show_high, show_low) clipping overlay
    /// visibility: [`resolve_clip_visibility`]'s output, computed once in the
    /// Basic tone panel (which sees the slider drags and the hold hotkey) and
    /// read by the preview painter. Transient, recomputed every frame.
    visible: (bool, bool),
    /// Rasterized clipping overlay texture, kept until stale (see
    /// [`ClipOverlayCache`]).
    cache: Option<ClipOverlayCache>,
}

impl ClipOverlayState {
    /// This frame's resolved `(show_high, show_low)`.
    ///
    /// Test-only: production code asks [`Self::any_visible`] whether to paint
    /// at all and [`Self::draw`] reads the pair directly, so exposing the
    /// tuple exists purely to assert on the resolution.
    #[cfg(test)]
    pub fn visible(&self) -> (bool, bool) {
        self.visible
    }

    /// Whether either end's overlay shows this frame — the guard the preview
    /// painter uses before doing any clipping work at all.
    pub fn any_visible(&self) -> bool {
        self.visible.0 || self.visible.1
    }

    /// Test-only: nothing in production reads the sticky bits back — the
    /// hotkey and triangle paths only flip them, and the resolution consumes
    /// them internally.
    #[cfg(test)]
    pub fn sticky_high(&self) -> bool {
        self.sticky_high
    }

    /// See [`Self::sticky_high`].
    #[cfg(test)]
    pub fn sticky_low(&self) -> bool {
        self.sticky_low
    }

    /// Flip one end's sticky overlay (a histogram triangle click).
    pub fn toggle_sticky_high(&mut self) {
        self.sticky_high = !self.sticky_high;
    }

    /// Flip the other end's sticky overlay. See [`Self::toggle_sticky_high`].
    pub fn toggle_sticky_low(&mut self) {
        self.sticky_low = !self.sticky_low;
    }

    /// Toggle the sticky clipping overlay (the toggle hotkey,
    /// `develop.clip-toggle`): both ends flip together to `!(high || low)` —
    /// pressing once when either or both are off turns both on; pressing again
    /// turns both off. Independent of the histogram triangles, which flip
    /// exactly one end each.
    pub fn toggle_sticky_both(&mut self) {
        let on = !(self.sticky_high || self.sticky_low);
        self.sticky_high = on;
        self.sticky_low = on;
    }

    /// Record this frame's Whites/Blacks alt-drag state, as observed by the
    /// Basic tone panel.
    pub fn set_alt(&mut self, high: bool, low: bool) {
        self.alt_high = high;
        self.alt_low = low;
    }

    /// Drop the alt-drag state on a frame the Basic tone panel did not run.
    ///
    /// The panel is the only observer of those drags, so in Develop fullscreen
    /// a drag that was live when fullscreen was entered can't be tracked
    /// anymore — treat it as released rather than leaving stale `true` values
    /// from the last real frame.
    pub fn clear_alt(&mut self) {
        self.alt_high = false;
        self.alt_low = false;
    }

    /// Resolve and store this frame's visibility from the triggers plus the
    /// live `hold` hotkey, returning what it resolved to.
    ///
    /// Called unconditionally (fullscreen or not) so the hold hotkey and the
    /// sticky toggle/triangle state keep working even with the Basic panel
    /// hidden — only the alt-drag inputs go away in fullscreen (see
    /// [`Self::clear_alt`]).
    pub fn resolve(&mut self, hold: bool) -> (bool, bool) {
        self.visible = resolve_clip_visibility(
            self.alt_high,
            self.alt_low,
            hold,
            self.sticky_high,
            self.sticky_low,
        );
        self.visible
    }

    /// Build (or reuse) and paint the highlight/shadow clipping overlay over
    /// `img_rect`, classified at the source RGBA's own resolution (not a
    /// coarse grid like the mask coverage overlay — clip boundaries are
    /// per-pixel exact, and the source is already preview-downsampled).
    /// Cached by `(shown_generation, modes, flash_step)`, so a static overlay
    /// (flash off) rebuilds only when the underlying render or the visible
    /// ends change, not every frame.
    ///
    /// `rgba` is **borrowed** from the live preview buffer. It used to be an
    /// owned `Vec<u8>`, cloned once per frame at the call site purely to
    /// sidestep a same-frame borrow of `self.preview`; taking it as a slice
    /// (see [`PreviewState::clip_split`]) deleted a ~7 MB per-frame
    /// allocation.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        ui: &egui::Ui,
        ctx: &egui::Context,
        img_rect: egui::Rect,
        w: usize,
        h: usize,
        rgba: &[u8],
        generation: u64,
        flashing: bool,
    ) {
        let (show_high, show_low) = self.visible;
        let modes = ClipModes {
            highlight: show_high,
            shadow: show_low,
        };

        // Flash: discretize wall-clock time into steps so the texture rebuilds
        // once per step rather than continuously, while still animating.
        let flash_step = flashing.then(|| {
            // Stay in f64 through the multiply (egui's `i.time` already is)
            // so the step count doesn't lose precision in long-running
            // sessions — an f32 accumulator would start rounding wall-clock
            // seconds after a few hours, making the flash phase jittery.
            let t = ctx.input(|i| i.time);
            (t * crate::CLIP_FLASH_RATE_HZ as f64 * 32.0) as u32 // 32 steps/cycle: smooth, not continuous
        });
        if flashing {
            // Keep animating while an overlay is visible; otherwise the preview
            // stays purely event-driven, per the accessibility setting's intent.
            ctx.request_repaint();
        }

        let stale = self.cache.as_ref().is_none_or(|c| {
            c.generation != generation || c.modes != modes || c.flash_step != flash_step
        });
        if stale {
            // Classified straight off the borrowed preview buffer — no
            // `RenderedImage` is built here, because building one would mean
            // owning a copy of those pixels for no other purpose.
            let overlay = clipping_overlay_rgba(rgba, modes);
            let flash_mul = match flash_step {
                Some(step) => {
                    let phase = (step as f32 / 32.0) * std::f32::consts::TAU;
                    0.5 + 0.5 * phase.sin()
                }
                None => 1.0,
            };
            let pixels: Vec<egui::Color32> = overlay
                .chunks_exact(4)
                .map(|px| {
                    let a = (px[3] as f32 * flash_mul).round().clamp(0.0, 255.0) as u8;
                    egui::Color32::from_rgba_unmultiplied(px[0], px[1], px[2], a)
                })
                .collect();
            let image = egui::ColorImage::new([w, h], pixels);
            let tex = ctx.load_texture("clip_overlay", image, egui::TextureOptions::LINEAR);
            self.cache = Some(ClipOverlayCache {
                generation,
                modes,
                flash_step,
                tex,
            });
        }

        if let Some(cache) = &self.cache {
            egui::Image::new(SizedTexture::new(cache.tex.id(), img_rect.size()))
                .paint_at(ui, img_rect);
        }
    }
}

#[cfg(test)]
#[path = "clip_overlay_tests.rs"]
mod clip_overlay_tests;
