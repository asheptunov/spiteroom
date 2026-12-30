//! Photo workspace navigation. Hover is read-only. Only deliberate actions
//! change the active editing target or commit a live crop.
use super::*;

pub(crate) fn photo_actions(app: &RpeApp) -> [bool; 4] {
    if app.session.module() != Module::Develop {
        return [false; 4];
    }
    let ready =
        app.develop.working_id.is_some() && app.develop.working_id == app.session.active_id();
    let history = crate::timeline::available(app);
    [
        ready && history[0],
        ready && history[1],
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
            cursor::switch(app, id);
        }
        return;
    }
    if app.develop.working_id != Some(active) {
        return;
    }
    match side {
        Side::Undo => app.undo(),
        Side::Redo => app.redo(),

        Side::Right | Side::Detail if app.crop_edit().is_some() => app.confirm_crop(),
        Side::Masks if app.crop_edit().is_some() => {
            app.set_develop_tool_mode(DevelopToolMode::Mask)
        }
        Side::Bottom if app.crop_edit().is_some() || app.mask_edit().is_some() => {
            app.set_develop_tool_mode(DevelopToolMode::Edit)
        }
        Side::Versions => app.set_develop_tool_mode(DevelopToolMode::Versions),
        _ => {}
    }
}

/// An open panel has no lens to click, so it offers the lens's way out of the
/// tool that is in its way.
pub(crate) fn finish_tool(app: &mut RpeApp, side: Side, ui: &mut egui::Ui, label: &str) {
    if ui.button(label).clicked() {
        photo_action(app, side);
    }
}

/// Ratings and what the camera recorded. Neither depends on the current tool.
pub(super) fn info(app: &mut RpeApp, ui: &mut egui::Ui) {
    ui.scope(|ui| review::evaluate(app, ui));
    ui.add_space(6.);
    details(app, ui);
}

pub(super) fn details(app: &mut RpeApp, ui: &mut egui::Ui) {
    if let Some(id) = cursor::photo(app) {
        crate::v2::section(ui, "Details", true, |ui| {
            crate::v2_details::show(app, ui, id)
        });
    }
}

pub(super) fn show(app: &mut RpeApp, side: Side, ui: &mut egui::Ui) {
    if app.develop.working_id.is_none() || app.develop.working_id != app.session.active_id() {
        ui.ctx().request_repaint();
        return;
    }
    if app.crop_edit().is_some() {
        finish_tool(app, side, ui, "Finish cropping");
        return;
    }
    if side == Side::Versions {
        if app.mask_edit().is_some() {
            finish_tool(app, side, ui, "Finish masking");
            return;
        }
        if crate::version_compare::active(app).is_some() {
            v2_develop::comparison_controls(app, ui);
            app.versions_controls(ui);
            return;
        }
        app.versions_controls(ui);
        crate::v2::section(ui, "Compare edits", false, |ui| {
            v2_develop::comparison_controls(app, ui)
        });
    } else {
        app.mask_sections(ui, true, true);
    }
}
