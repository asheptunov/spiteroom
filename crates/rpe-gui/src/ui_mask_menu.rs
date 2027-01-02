use super::*;
pub(super) fn menu(
    app: &mut RpeApp,
    ui: &mut Ui,
    index: usize,
    subject: &Subject,
    action: &mut Option<MaskAction>,
    pending: &mut Option<usize>,
) {
    crate::v2::menu(ui);
    if ui.button("Select mask").clicked() {
        *action = Some(MaskAction::Select(index));
        ui.close();
    }
    if ui.button("Duplicate mask").clicked() {
        *action = Some(MaskAction::Duplicate(index));
        ui.close();
    }
    if ui.button("Rename mask").clicked() {
        start_rename(app, index);
        ui.close();
    }
    if ui.button("Invert mask").clicked() {
        invert(app, index);
        ui.close();
    }
    let n = app.develop.working().masks.len();
    if index > 0 && ui.button("Move up").clicked() {
        *action = Some(MaskAction::Move(index, index - 1));
        ui.close();
    }
    if index + 1 < n && ui.button("Move down").clicked() {
        *action = Some(MaskAction::Move(index, index + 1));
        ui.close();
    }
    ui.separator();
    for op in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
        if let Some(ComponentAction::Add(g, op)) = app.component_operation_menu(
            ui,
            index,
            op,
            subject.clone(),
            app.subject.is_busy(),
            false,
        ) {
            app.enter_mask_mode();
            if let Some(edit) = app.mask_edit_mut() {
                edit.active = Some(index);
                edit.active_component = 0;
                edit.show_overlay = true;
                edit.preview_before = false;
            }
            app.add_component(g, op);
            ui.close();
        }
    }
    ui.separator();
    if ui
        .button(RichText::new("Delete mask and adjustments").color(ui.visuals().error_fg_color))
        .clicked()
    {
        *pending = Some(index);
        ui.close();
    }
}

pub(super) fn start_rename(app: &mut RpeApp, index: usize) {
    app.enter_mask_mode();
    let name = app.develop.working().masks[index]
        .name
        .clone()
        .unwrap_or_default();
    if let Some(edit) = app.mask_edit_mut() {
        edit.review.rename_child = None;
        edit.review.rename = Some((index, name));
    }
}

pub(super) fn rename_field(app: &mut RpeApp, ui: &mut Ui, index: usize) {
    let Some((row, draft)) = app.mask_edit_mut().and_then(|e| e.review.rename.as_mut()) else {
        return;
    };
    if *row != index {
        return;
    }
    let width = (ui.available_width() - 74.).max(36.);
    let response = ui.add_sized(
        [width, 34.],
        crate::v2::field(ui, draft)
            .hint_text("Mask name")
            .char_limit(80)
            .desired_width((width - 32.).max(1.)),
    );
    if ui.ctx().memory(|m| m.focused().is_none()) && !response.lost_focus() {
        response.request_focus();
    }
    let save = icon(ui, "Save mask name", "check").clicked();
    let cancel = icon(ui, "Cancel rename", "close").clicked();
    if save || cancel {
        finish_rename(app, save);
    }
}

pub(super) fn finish_rename(app: &mut RpeApp, save: bool) {
    let Some((index, draft)) = app.mask_edit_mut().and_then(|e| e.review.rename.take()) else {
        return;
    };
    let component = app
        .mask_edit_mut()
        .and_then(|edit| edit.review.rename_child.take());
    if save {
        if let Some(mask) = app.develop.working_mut().masks.get_mut(index) {
            let name = draft.trim();
            let new = (!name.is_empty()).then(|| name.to_owned());
            let slot = match component {
                Some(c) => {
                    let Some(child) = mask.components.get_mut(c) else {
                        return;
                    };
                    &mut child.name
                }
                None => &mut mask.name,
            };
            if *slot != new {
                *slot = new;
                app.stage_working(DevelopAction::Mask);
            }
        }
    }
}
