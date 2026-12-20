//! Photo workspace navigation. Hover is read-only. Only deliberate actions
//! change the active editing target or commit a live crop.
use super::*;

pub(crate) fn photo_actions(app: &RpeApp) -> [bool; 4] {
    if app.session.module() != Module::Develop {
        return [false; 4];
    }
    let ready =
        app.develop.working_id.is_some() && app.develop.working_id == app.session.active_id();
    [
        ready && !app.develop.history.undo.is_empty(),
        ready && !app.develop.history.redo.is_empty(),
        app.review.can_step(app, -1),
        app.review.can_step(app, 1),
    ]
}

pub(crate) fn photo_action(app: &mut RpeApp, side: Side) {
    if app.session.module() != Module::Develop {
        return;
    }
    let Some(active) = app.session.active_id() else {
        return;
    };
    if matches!(side, Side::Next | Side::Previous) {
        let delta = if side == Side::Previous { -1 } else { 1 };
        if let Some(id) = neighbor(&app.review.order(app), active, delta) {
            app.session.select_single(id);
        } else {
            app.cull_toast.show(
                crate::cull_toast::ToastMessage {
                    glyph: if delta < 0 { "‹" } else { "›" }.into(),
                    text: if delta < 0 {
                        "No previous photo"
                    } else {
                        "No next photo"
                    }
                    .into(),
                    ..Default::default()
                },
                std::time::Instant::now(),
            );
        }
        return;
    }
    if app.develop.working_id != Some(active) {
        return;
    }
    match side {
        Side::Undo => app.undo(),
        Side::Redo => app.redo(),

        Side::Versions if app.crop_edit().is_none() => {
            app.set_develop_tool_mode(DevelopToolMode::Versions)
        }
        _ => {}
    }
}

pub(super) fn show(app: &mut RpeApp, side: Side, ui: &mut egui::Ui) {
    if app.develop.working_id.is_none() || app.develop.working_id != app.session.active_id() {
        ui.ctx().request_repaint();
        return;
    }
    if app.crop_edit().is_some() {
        v2_develop::crop_choices(app, ui);
        return;
    }
    if side == Side::Versions {
        if app.mask_edit().is_some() {
            if !ui.button("Finish masking and view versions").clicked() {
                return;
            }
            app.set_develop_tool_mode(DevelopToolMode::Versions);
        }
        app.versions_controls(ui);
        crate::v2::section(ui, "Compare edits", false, |ui| {
            v2_develop::comparison_controls(app, ui)
        });
    } else {
        app.mask_sections(ui, true, true);
    }
}
