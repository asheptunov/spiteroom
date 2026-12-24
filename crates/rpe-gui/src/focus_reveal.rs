//! Scrolls to a control that Tab focused outside the visible part of a panel
//! (#603).
use egui::accesskit::{Action, ActionRequest, TreeId};
use egui::{Event, Id, RawInput, Ui};

#[derive(Default)]
pub(crate) struct FocusReveal {
    seen: Option<Id>,
    reveal: Option<Id>,
}

impl egui::Plugin for FocusReveal {
    fn debug_name(&self) -> &'static str {
        "focus reveal"
    }

    /// egui already scrolls any panel to a control when a screen reader asks.
    fn input_hook(&mut self, input: &mut RawInput) {
        if let Some(id) = self.reveal.take() {
            input
                .events
                .push(Event::AccessKitActionRequest(ActionRequest {
                    action: Action::ScrollIntoView,
                    target_tree: TreeId::ROOT,
                    target_node: id.accesskit_id(),
                    data: None,
                }));
        }
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx();
        let focused = ctx.memory(|m| m.focused());
        if focused == self.seen {
            return;
        }
        self.seen = focused;
        // A click must not move what is under the pointer.
        if ctx.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            return;
        }
        let Some(id) = focused else { return };
        let widget = ctx.viewport(|v| v.this_pass.widgets.get(id).copied());
        if widget.is_some_and(|w| !w.interact_rect.expand(1.).contains_rect(w.rect)) {
            self.reveal = Some(id);
            ctx.request_repaint();
        }
    }
}
