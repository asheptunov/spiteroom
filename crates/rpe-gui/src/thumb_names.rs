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

/// What a Classic thumbnail shows in place of its picture, if anything.
pub(crate) fn state(tile: &crate::edited_thumb::Tile, gone: bool) -> &'static str {
    use crate::edited_thumb::Tile;
    match tile {
        _ if gone => ", file not found",
        Tile::Image(_) => "",
        Tile::Loading => ", loading",
        Tile::Unavailable { edited: true } => ", edited preview unavailable",
        Tile::Unavailable { edited: false } => ", no preview",
    }
}

/// Expose a photo as a selectable item. As a toggle button, screen readers
/// called every photo "button, on" or "button, off".
pub(crate) fn speak(response: &egui::Response, words: &str, selected: bool) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words));
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::ListBoxOption);
        node.clear_toggled();
        node.set_selected(selected);
    });
}

/// Name a Classic thumbnail. A labelled one also says so on hover, because its
/// border shows the label by color alone.
pub(crate) fn announce(
    response: egui::Response,
    words: String,
    state: &str,
    selected: bool,
    label: ColorLabel,
) -> egui::Response {
    let spoken = format!("{words}{state}");
    speak(&response, &spoken, selected);
    if label == ColorLabel::None {
        response
    } else {
        response.on_hover_text(words)
    }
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
