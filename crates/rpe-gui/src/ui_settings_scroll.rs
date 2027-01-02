//! Scrolling over the photo, on the Interface settings tab of both
//! interfaces (#755). The gesture is the same binding the Keyboard tab edits.

use super::*;

const GESTURE_ID: &str = "develop.scroll-photos";
/// Stored binding and what the list shows for it.
const CHOICES: [(&str, &str); 4] = [
    ("Alt", "Alt+scroll"),
    ("Shift", "Shift+scroll"),
    ("Scroll", "Scroll"),
    ("", "Off"),
];

pub(super) fn controls(ui: &mut egui::Ui, overlay: &mut SettingsOverlay) {
    ui.add_space(12.);
    full::heading(ui, "Scrolling");
    if let Some(row) = overlay.rows.iter_mut().find(|row| row.id == GESTURE_ID) {
        gesture(ui, &mut row.chord);
    }
    for (value, label, help) in [
        (
            &mut overlay.scroll_reverse.photos,
            "Reverse direction for changing photos",
            "Swap which way you scroll to reach the next photo.",
        ),
        (
            &mut overlay.scroll_reverse.moving,
            "Reverse direction for moving around a photo",
            "Move a zoomed photo the opposite way when you scroll, like a scroll bar.",
        ),
    ] {
        super::jump_target(label, v2::toggle(ui, value, label)).on_hover_text(help);
    }
}

fn gesture(ui: &mut egui::Ui, binding: &mut String) {
    const HELP: &str = "Choose how to change photos with a mouse wheel or trackpad. \
        With \u{2018}Scroll\u{2019} selected, scrolling can\u{2019}t move around a zoomed photo. \
        With \u{2018}Shift+scroll\u{2019} selected, a mouse wheel can\u{2019}t move the photo sideways.";
    let off = binding.is_empty() || binding.eq_ignore_ascii_case("none");
    // A modifier picked on the Keyboard tab is listed by its own name.
    let shown = CHOICES
        .iter()
        .find(|(stored, _)| {
            if stored.is_empty() {
                off
            } else {
                binding.eq_ignore_ascii_case(stored)
            }
        })
        .map_or_else(|| format!("{binding}+scroll"), |(_, name)| name.to_string());
    ui.horizontal(|ui| {
        let label = super::jump_target(
            "Change photos with",
            ui.label("Change photos with").on_hover_text(HELP),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt("scroll changes photos")
                .selected_text(shown.as_str())
                .show_ui(ui, |ui| {
                    for (stored, name) in CHOICES {
                        if ui.selectable_label(shown == name, name).clicked() {
                            *binding = stored.to_string();
                        }
                    }
                })
                .response
                .labelled_by(label.id)
                .on_hover_text(HELP);
        });
    });
}
