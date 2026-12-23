//! Photos whose RAW type can't be edited yet (#593): Develop shows the
//! camera's own preview and says so, in place of a wrong picture.

use super::*;

pub(crate) const MESSAGE: &str = "Preview only. Small RAW (sRAW, mRAW) and linear DNG files \
     can\u{2019}t be edited or exported yet.";

/// Draw the camera preview if `id` can't be edited. Returns whether it did.
pub(crate) fn show(app: &mut RpeApp, ui: &mut egui::Ui, id: AssetId) -> bool {
    let Some((path, frame)) = app
        .asset(id)
        .filter(|a| !rpe_core::raw::is_editable(&a.metadata))
        .map(|a| (a.path.clone(), a.frame_index))
    else {
        return false;
    };
    // The camera preview belongs to a roll file's first frame.
    let texture = (frame == 0)
        .then(|| app.images.preview(ui.ctx(), id, &path))
        .flatten();
    let area = ui.max_rect();
    let mut note = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area.shrink(12.))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    note.label(MESSAGE);
    let top = note.min_rect().bottom() + 12.;
    let space = egui::Rect::from_min_max(egui::pos2(area.left(), top), area.max);
    if let Some(texture) = texture.filter(|_| space.is_positive()) {
        let size = texture.size_vec2();
        let scale = (space.width() / size.x).min(space.height() / size.y);
        ui.put(
            egui::Rect::from_center_size(space.center(), size * scale),
            egui::Image::new(&texture)
                .fit_to_exact_size(size * scale)
                .alt_text("Camera preview"),
        );
    }
    true
}

#[cfg(test)]
#[path = "ui_preview_only_tests.rs"]
mod tests;
