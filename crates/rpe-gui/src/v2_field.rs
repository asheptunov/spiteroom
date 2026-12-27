//! Every text box in the app. New UI rounds the corners, so the text has to
//! start further in. `clippy.toml` keeps plain egui text boxes out.
use egui::{Margin, TextBuffer, TextEdit, Ui};

/// One line of text.
#[expect(clippy::disallowed_methods, reason = "the shared text box itself")]
pub(crate) fn field<'a>(ui: &Ui, text: &'a mut dyn TextBuffer) -> TextEdit<'a> {
    inset(ui, TextEdit::singleline(text), 7)
}

/// Several lines of text.
#[expect(clippy::disallowed_methods, reason = "the shared text box itself")]
pub(crate) fn text_area<'a>(ui: &Ui, text: &'a mut dyn TextBuffer) -> TextEdit<'a> {
    inset(ui, TextEdit::multiline(text), 10)
}

fn inset<'a>(ui: &Ui, edit: TextEdit<'a>, vertical: i8) -> TextEdit<'a> {
    if super::enabled(ui.ctx()) {
        edit.margin(Margin::symmetric(16, vertical))
    } else {
        edit
    }
}

#[test]
fn text_starts_clear_of_the_rounded_corners() {
    let ctx = egui::Context::default();
    super::enable(&ctx, true);
    let _ = ctx.run_ui(Default::default(), |ui| {
        let radius = f32::from(ui.visuals().widgets.inactive.corner_radius.nw);
        let (mut one, mut many) = (String::from("a"), String::from("a\nb\nc"));
        for (edit, lines) in [(field(ui, &mut one), 1), (text_area(ui, &mut many), 3)] {
            let out = edit.show(ui);
            let outer = out.response.response.rect;
            let gap = out.galley_pos - outer.min;
            // The corner cannot be rounder than half the box.
            let radius = radius.min(outer.height() / 2.);
            // How far the corner reaches in at the top of the first letters.
            let above = (radius - gap.y).max(0.);
            let corner = radius - (radius * radius - above * above).sqrt();
            assert!(gap.x >= corner + 8., "{lines} lines: {gap:?}, {corner}");
        }
    });
}
