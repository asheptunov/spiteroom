//! `impl RpeApp` methods for the move-mask keyboard nudge.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Reorder a mask within `working.masks`, changing which mask paints on top
    /// where masks overlap (the render tail applies them in Vec order). The
    /// active-mask selection follows the moved mask so the editor stays on it,
    /// and the change rides the normal settle → undo path (`commit_edit`).
    pub(crate) fn move_mask(&mut self, from: usize, to: usize) {
        let n = self.develop.working().masks.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let mask = self.develop.working_mut().masks.remove(from);
        self.develop.working_mut().masks.insert(to, mask);
        // Keep `active` pointing at the mask the user moved (Lightroom keeps the
        // grabbed layer selected), and drop any stale overlay/handle drag.
        if let Some(edit) = self.mask_edit_mut() {
            edit.active = edit.active.map(|index| {
                if index == from {
                    to
                } else if from < index && index <= to {
                    index - 1
                } else if to <= index && index < from {
                    index + 1
                } else {
                    index
                }
            });
            edit.active_component = 0;
            edit.handle_drag = None;
            edit.overlay = None;
        }
        self.stage_working(DevelopAction::Mask);
    }
}
