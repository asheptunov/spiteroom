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
        Side::Masks if app.crop_edit().is_none() => app.enter_mask_mode(),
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
        let (label, target) = if side == Side::Masks {
            ("Apply crop and edit masks", DevelopToolMode::Mask)
        } else {
            ("Apply crop and view versions", DevelopToolMode::Versions)
        };
        if ui.button(label).clicked() {
            app.set_develop_tool_mode(target);
        }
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
        ui.collapsing("Compare edits", |ui| {
            v2_develop::comparison_controls(app, ui)
        });
    } else if app.mask_edit().is_some() {
        if ui.button("Edit whole image").clicked() {
            app.set_develop_tool_mode(DevelopToolMode::Edit);
            return;
        }
        app.mask_sections(ui, true, true);
    } else {
        if ui.button("Edit masks").clicked() {
            app.enter_mask_mode();
            return;
        }
        for (index, mask) in app.develop.working().masks.iter().enumerate() {
            let title = format!("{} · {}", index + 1, mask_kind_label(mask));
            if ui.button(title).clicked() {
                app.enter_mask_mode();
                if let Some(edit) = app.mask_edit_mut() {
                    edit.active = Some(index);
                }
                return;
            }
        }
    }
}
