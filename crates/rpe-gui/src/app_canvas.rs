//! `impl RpeApp` methods for canvas/tool control: mode switches, comparison and mask-mode entry.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// The selected Develop sidebar workspace, projected from the canvas.
    pub(crate) fn tool_mode(&self) -> DevelopToolMode {
        self.canvas.tool()
    }

    pub(crate) fn crop_edit(&self) -> Option<&CropEdit> {
        self.canvas.crop()
    }

    pub(crate) fn crop_edit_mut(&mut self) -> Option<&mut CropEdit> {
        self.canvas.crop_mut()
    }

    pub(crate) fn mask_edit(&self) -> Option<&MaskEdit> {
        self.canvas.mask()
    }

    pub(crate) fn mask_edit_mut(&mut self) -> Option<&mut MaskEdit> {
        self.canvas.mask_mut()
    }

    /// Take the crop session out of the canvas, returning to Edit. The
    /// replacement for `crop_edit.take()`: a payload cannot be removed without
    /// also leaving the mode that owns it, which is the point.
    pub(crate) fn take_crop_edit(&mut self) -> Option<CropEdit> {
        match std::mem::replace(&mut self.canvas, CanvasMode::Edit) {
            CanvasMode::Crop(edit) => Some(edit),
            other => {
                self.canvas = other;
                None
            }
        }
    }

    /// The before/after comparison state the canvas is actually allowed to
    /// show this frame — the single gate that makes #245 unrepresentable.
    ///
    /// A comparison shell only exists in the two modes with no canvas tool.
    /// While cropping, the canvas shows the live full-frame rect and never a
    /// comparison. While masking, the *only* before signal is Mask mode's own
    /// per-mask preview (`preview_before` or the held key), which omits just
    /// the active mask rather than the whole recipe; the generic `shell` and
    /// `toggled_before` are not consulted at all. So a comparison left set
    /// before a tool took the canvas cannot reach the renderer, cannot draw
    /// coverage tint or gradient handles over the before image, and cannot
    /// make a drag edit a mask the user is not looking at.
    pub(crate) fn comparison(&self) -> BeforeAfter {
        match self.canvas {
            CanvasMode::Crop(_) => BeforeAfter::default(),
            _ if self.preview_state.mask_peek.is_some() => BeforeAfter {
                holding_before: true,
                ..BeforeAfter::default()
            },
            CanvasMode::Mask(_) => BeforeAfter {
                holding_before: self.mask_before_preview_active(),
                ..BeforeAfter::default()
            },
            CanvasMode::Edit | CanvasMode::Versions => self.preview_state.before_after(),
        }
    }

    /// The single state transition for Develop tool selection. Moving away
    /// from Crop confirms its live write-through edit; moving away from Mask
    /// clears the session and its preview overlay.
    ///
    /// Each arm ends with `self.canvas` holding exactly the target variant.
    /// The `debug_assert!` that used to enumerate the four legal
    /// (mode, crop?, mask?) triples out of sixteen is gone: with the payload
    /// inside the variant there are only four states to begin with.
    pub(crate) fn set_develop_tool_mode(&mut self, target: DevelopToolMode) {
        match target {
            DevelopToolMode::Edit => {
                self.confirm_crop();
                self.exit_mask_mode();
                self.canvas = CanvasMode::Edit;
            }
            DevelopToolMode::Crop => {
                self.exit_mask_mode();
                self.enter_crop_mode();
            }
            DevelopToolMode::Mask => {
                self.confirm_crop();
                self.enter_mask_mode();
            }
            DevelopToolMode::Versions => {
                self.confirm_crop();
                self.exit_mask_mode();
                self.canvas = CanvasMode::Versions;
            }
        }
    }

    /// `M`: enter masking mode, or leave it if already active.
    pub(crate) fn toggle_mask_mode(&mut self) {
        let target = if self.tool_mode() == DevelopToolMode::Mask {
            DevelopToolMode::Edit
        } else {
            DevelopToolMode::Mask
        };
        self.set_develop_tool_mode(target);
    }

    /// Enter masking mode, selecting the most recent existing mask (Lightroom
    /// shows the latest) or leaving `active` empty until the first stroke or
    /// "+ Add" creates one. A no-op while cropping — the two tools are
    /// mutually exclusive and crop owns the pointer.
    pub(crate) fn enter_mask_mode(&mut self) {
        if !matches!(self.canvas, CanvasMode::Edit | CanvasMode::Versions) {
            return;
        }
        crate::version_compare::close(self);
        // Masking and the before/after comparison are mutually exclusive: the
        // pointer belongs to the mask, not a compare view, and the mask overlay
        // is only meaningful over the edited image. Reset to the plain
        // after-view on entry (symmetric with the compare controls cancelling
        // masking below).
        self.preview_state
            .before_after_mut()
            .set_shell(ComparisonShell::Single);
        self.preview_state.before_after_mut().toggled_before = false;
        self.catalog_flow.mask_entry = Some(self.develop.working().clone());
        self.canvas = CanvasMode::Mask(Box::new(MaskEdit {
            review: Default::default(),
            active: self.develop.working().masks.len().checked_sub(1),
            allow_lazy_brush: true,
            placement: None,
            brush: BrushParams::default(),
            painting: false,
            show_overlay: true,
            preview_before: false,
            overlay: None,
            handle_drag: None,
            body_drag: None,
            active_component: 0,
        }));
    }

    pub(crate) fn exit_mask_mode(&mut self) {
        if matches!(self.canvas, CanvasMode::Mask(_)) {
            self.canvas = CanvasMode::Edit;
            self.catalog_flow.mask_entry = None;
        }
    }

    /// Switch the before/after comparison shell, cancelling any masking session.
    /// Wipe/Split always show the unedited image and Single-with-before shows it
    /// too, so comparing and masking are mutually exclusive — the pointer belongs
    /// to the compare view. `Single` (the plain after-view) is neutral, but we
    /// still exit masking only when leaving after-view; entering `Single` from a
    /// compare shell doesn't re-enter masking.
    pub(crate) fn set_comparison_shell(&mut self, shell: ComparisonShell) {
        if shell != ComparisonShell::Single {
            self.exit_mask_mode();
        }
        self.preview_state.before_after_mut().set_shell(shell);
    }

    /// Toggle the Single-shell "show before" preview. Turning it on shows the
    /// unedited image, so it cancels masking; turning it back off does not
    /// re-enter masking. No-op outside the Single shell (Wipe/Split have no
    /// before toggle).
    pub(crate) fn toggle_before(&mut self) {
        if self.preview_state.before_after().shell != ComparisonShell::Single {
            return;
        }
        let showing_before = !self.preview_state.before_after().toggled_before;
        if showing_before {
            self.exit_mask_mode();
        }
        self.preview_state.before_after_mut().toggled_before = showing_before;
    }

    /// Whether Mask mode is currently showing the recipe with its active mask
    /// omitted. The same semantic hold-before key used by normal Develop
    /// comparison becomes mask-specific while a mask session owns the canvas.
    pub(crate) fn mask_before_preview_active(&self) -> bool {
        self.preview_state.mask_peek.is_some()
            || self.mask_edit().is_some_and(|edit| {
                edit.active
                    .is_some_and(|index| index < self.develop.working().masks.len())
                    && (edit.preview_before || self.preview_state.before_after().holding_before)
            })
    }

    /// Toggle Mask mode's sticky before preview. Unlike generic before/after,
    /// this deliberately keeps the masking session alive and changes no recipe.
    pub(crate) fn toggle_mask_before_preview(&mut self) {
        let valid_active = self.mask_edit().is_some_and(|edit| {
            edit.active
                .is_some_and(|index| index < self.develop.working().masks.len())
        });
        if valid_active {
            if let Some(edit) = self.mask_edit_mut() {
                edit.preview_before = !edit.preview_before;
            }
        }
    }

    /// Resolve the view-only Mask-before recipe only while its hold/toggle is
    /// active. Production preview selection and headless rendered-output tests
    /// share this exact seam.
    pub(crate) fn mask_before_settings(&self) -> Option<DevelopSettings> {
        if !self.mask_before_preview_active() {
            return None;
        }
        if let Some((index, component)) = self.preview_state.mask_peek {
            if let Some(c) = component {
                let mut before = self.develop.working().clone();
                let mask = before.masks.get_mut(index)?;
                if c >= mask.components.len() || mask.components.len() < 2 {
                    return None;
                }
                mask.components.remove(c);
                mask.components[0].op = CombineOp::Add;
                return Some(before);
            }
            return mask_before_compare_settings(self.develop.working(), index);
        }
        let active = self.mask_edit()?.active?;
        mask_before_compare_settings(self.develop.working(), active)
    }

    /// Toggle the sticky clipping overlay (the toggle hotkey, `develop.clip-toggle`):
    /// both ends flip together to `!(high || low)` — pressing once when either or
    /// both are off turns both on; pressing again turns both off. Independent of
    /// the histogram triangles, which flip exactly one end each.
    pub(crate) fn toggle_clip_sticky(&mut self) {
        self.preview_state.clip_mut().toggle_sticky_both();
    }
}
