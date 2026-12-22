//! Undo and Redo in the File menu.
use super::*;

/// Undo and Redo for the current workspace: develop edits, or library changes.
pub(super) fn history_menu(app: &mut RpeApp, ui: &mut egui::Ui) {
    let edit = app.session.module() == Module::Develop;
    let gallery = v2_library::gallery_actions(app);
    if ui
        .add_enabled(
            if edit {
                !app.develop.history.undo.is_empty()
            } else {
                gallery[0]
            },
            egui::Button::new("Undo"),
        )
        .clicked()
    {
        if edit {
            app.undo();
        } else {
            v2_library::gallery_action(app, v2_glass::Side::Undo);
        }
    }
    if ui
        .add_enabled(
            if edit {
                !app.develop.history.redo.is_empty()
            } else {
                gallery[1]
            },
            egui::Button::new("Redo"),
        )
        .clicked()
    {
        if edit {
            app.redo();
        } else {
            v2_library::gallery_action(app, v2_glass::Side::Redo);
        }
    }
}
