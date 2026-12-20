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
