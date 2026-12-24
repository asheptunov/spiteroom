//! Slider values as text. Without it a screen reader turns the position on the
//! rail into a percentage, so Exposure -0.65 was read as 44% (#603).
use egui::{accesskit::Role, Id, Response, Ui};

/// Speak the number the slider's own field shows, including its sign.
pub(crate) fn slider(response: &Response, shown: &str) {
    // While the number is being typed, the response is the text field's.
    if response.has_focus() && response.ctx.text_edit_focused() {
        return;
    }
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_value(shown));
}

/// Every other slider: its plain number.
pub(crate) struct SpokenValues;

impl egui::Plugin for SpokenValues {
    fn debug_name(&self) -> &'static str {
        "spoken values"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let silent: Vec<(Id, f64)> = ui.ctx().viewport(|v| {
            let nodes = v.this_pass.accesskit_state.iter().flat_map(|s| &s.nodes);
            nodes
                .filter(|(_, n)| n.role() == Role::Slider && n.value().is_none())
                .filter_map(|(id, n)| Some((*id, n.numeric_value()?)))
                .collect()
        });
        for (id, number) in silent {
            let text = format!("{number:.2}");
            let text = text.trim_end_matches('0').trim_end_matches('.');
            ui.ctx()
                .accesskit_node_builder(id, |node| node.set_value(text));
        }
    }
}
