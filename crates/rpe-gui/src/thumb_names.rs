//! Color labels, ratings and flags in words, so a thumbnail does not rely on
//! hue or small glyphs alone (#527).
use super::*;

/// The photo's name followed by its marks, for screen readers and hover help.
pub(crate) fn describe(name: &str, label: ColorLabel, rating: u8, flag: Flag) -> String {
    let mut out = name.to_owned();
    if label != ColorLabel::None {
        let color = label.as_str();
        let mut first = color.chars();
        let initial = first.next().into_iter().flat_map(char::to_uppercase);
        out.push_str(&format!(
            ", {}{} label",
            initial.collect::<String>(),
            first.as_str()
        ));
    }
    if rating > 0 {
        let stars = if rating == 1 { "star" } else { "stars" };
        out.push_str(&format!(", {rating} {stars}"));
    }
    match flag {
        Flag::Pick => out.push_str(", picked"),
        Flag::Reject => out.push_str(", rejected"),
        Flag::Unflagged => {}
    }
    out
}

/// The label dot on a gallery tile. The colorblind setting adds its initial,
/// matching the swatches.
pub(crate) fn label_dot(ui: &egui::Ui, painter: &egui::Painter, at: egui::Pos2, label: ColorLabel) {
    if !crate::v2::colorblind(ui.ctx()) {
        painter.circle_filled(at, 4., label_color(label));
        return;
    }
    painter.circle_filled(at, 8., label_color(label));
    let initial = label.as_str().chars().next().into_iter();
    painter.text(
        at,
        egui::Align2::CENTER_CENTER,
        initial.flat_map(char::to_uppercase).collect::<String>(),
        egui::FontId::proportional(12.),
        egui::Color32::BLACK,
    );
}
