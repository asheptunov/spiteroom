//! Keeps keyboard focus on controls that exist (#599).
use egui::{Id, Ui};

/// egui reports the focused control to screen readers even when it was not
/// drawn, and the accessibility tree panics on a control it does not contain.
/// Focus can point at one after a dialog closes, the interface is switched, or
/// code focuses a control that first appears next frame.
#[derive(Default)]
pub(crate) struct FocusGuard {
    /// Not drawn last pass. It gets one more, then loses focus for good.
    waiting: Option<Id>,
}

impl egui::Plugin for FocusGuard {
    fn debug_name(&self) -> &'static str {
        "focus guard"
    }

    fn on_begin_pass(&mut self, ui: &mut Ui) {
        if let Some(id) = self.waiting {
            ui.memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(id);
                }
            });
        }
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let waited = self.waiting.take();
        let Some(id) = ui.memory(|m| m.focused()) else {
            return;
        };
        let missing = ui.ctx().viewport(|v| {
            let tree = v.this_pass.accesskit_state.as_ref();
            tree.is_some_and(|tree| !tree.nodes.contains_key(&id))
        });
        if missing {
            ui.memory_mut(|m| m.surrender_focus(id));
            if waited != Some(id) {
                self.waiting = Some(id);
                ui.ctx().request_repaint();
            }
        }
    }
}

#[cfg(test)]
#[path = "focus_guard_tests.rs"]
mod tests;
