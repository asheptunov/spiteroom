//! Gallery mask navigator. The selected layer stays the edit target during
//! hover previews and while the eye temporarily bypasses a different layer.
use super::*;
use crate::v2::{icon, toggle};
use egui::{RichText, Ui};

type Subject = Option<(AssetId, PathBuf)>;

pub(super) fn list(
    app: &mut RpeApp,
    ui: &mut Ui,
    active: Option<usize>,
    subject: &Subject,
    action: &mut Option<MaskAction>,
) {
    ui.horizontal_wrapped(|ui| {
        let add = icon(ui, "Add mask", "plus");
        egui::Popup::menu(&add).show(|ui| {
            crate::v2::menu(ui);
            for (label, geometry) in [
                ("Brush", empty_brush_geometry()),
                ("Linear", default_linear_geometry()),
                ("Radial", default_radial_geometry()),
                ("Rectangle", default_rect_geometry()),
            ] {
                if ui.button(label).clicked() {
                    *action = Some(MaskAction::AddGeometry(geometry));
                    ui.close();
                }
            }
            if let Some((asset, path)) = subject {
                ui.menu_button("AI Select", |ui| {
                    crate::v2::menu(ui);
                    ui.small("First use downloads a model.");
                    for ai in subject_select::AiTarget::GALLERY {
                        if ui
                            .add_enabled(!app.subject.is_busy(), egui::Button::new(ai.label()))
                            .on_hover_text(ai.tooltip())
                            .clicked()
                        {
                            app.subject_error = None;
                            app.subject.start(
                                ui.ctx(),
                                path.clone(),
                                app.develop.working().clone(),
                                subject_select::SubjectTarget {
                                    asset: *asset,
                                    kind: subject_select::SubjectTargetKind::NewMask,
                                    op: CombineOp::Add,
                                    ai,
                                    anchor: app.develop.working().crop.unwrap_or_default(),
                                },
                            );
                            egui::Popup::close_all(ui.ctx());
                        }
                    }
                });
            }
        });
        if let Some(edit) = app.mask_edit_mut() {
            toggle(ui, &mut edit.show_overlay, "Show coverage");
        }
    });
    if let Some(status) = app.subject.status() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(status);
        });
    }
    if let Some(err) = &app.subject_error {
        ui.colored_label(ui.visuals().error_fg_color, err);
    }
    let count = app.develop.working().masks.len();
    if count == 0 {
        ui.weak("Add a mask or paint on the image.");
    }
    let mut hover = None;
    let mut held = None;
    for index in 0..count {
        let selected = active == Some(index);
        let mask = &app.develop.working().masks[index];
        let title = format!("{} · {}", index + 1, mask_kind_label(mask));
        let inverted = mask.invert;
        let row = ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                let (rect, thumb) =
                    ui.allocate_exact_size(egui::vec2(49., 36.), egui::Sense::click());
                overlay::thumbnail(app, ui, index, rect);
                let label = ui.add_sized(
                    [(ui.available_width() - 82.).max(55.), 32.],
                    egui::Button::selectable(selected, title.clone()).truncate(),
                );
                let select = label.union(thumb);
                if select.clicked() {
                    *action = Some(MaskAction::Select(index));
                }
                select.context_menu(|ui| menu(app, ui, index, subject, action));
                let eye = icon(ui, &format!("Hold to hide mask {}", index + 1), "eye");
                if eye.is_pointer_button_down_on() {
                    held = Some(index);
                }
                let more = icon(ui, &format!("Mask {} actions", index + 1), "more");
                egui::Popup::menu(&more).show(|ui| menu(app, ui, index, subject, action));
            });
            if selected {
                ui.horizontal_wrapped(|ui| {
                    if index > 0 && icon(ui, "Move mask up", "up").clicked() {
                        *action = Some(MaskAction::Move(index, index - 1));
                    }
                    if index + 1 < count && icon(ui, "Move mask down", "down").clicked() {
                        *action = Some(MaskAction::Move(index, index + 1));
                    }
                    if icon(
                        ui,
                        if inverted {
                            "Remove inversion"
                        } else {
                            "Invert mask"
                        },
                        "invert",
                    )
                    .clicked()
                    {
                        invert(app, index);
                    }
                    if icon(ui, "Rename mask", "pencil").clicked() {
                        start_rename(app, index);
                    }
                    if icon(ui, "Delete mask and its adjustments", "trash").clicked() {
                        *action = Some(MaskAction::Delete);
                    }
                    if inverted {
                        ui.small("Inverted");
                    }
                });
            }
            rename_field(app, ui, index);
        });
        if row.response.contains_pointer() {
            hover = Some(index);
        }
    }
    if let Some(edit) = app.mask_edit_mut() {
        if edit.review.hover != hover || edit.review.held != held {
            ui.ctx().request_repaint();
        }
        edit.review.hover = hover;
        edit.review.held = held;
        edit.review.pass = ui.ctx().cumulative_pass_nr();
        if action.is_some() {
            edit.review.rename = None;
            edit.review.hover = None;
            edit.review.held = None;
            edit.show_overlay = true;
            edit.preview_before = false;
        }
    }
}

fn invert(app: &mut RpeApp, index: usize) {
    let mask = &mut app.develop.working_mut().masks[index];
    mask.invert = !mask.invert;
    app.stage_working(DevelopAction::Mask);
}

fn menu(
    app: &mut RpeApp,
    ui: &mut Ui,
    index: usize,
    subject: &Subject,
    action: &mut Option<MaskAction>,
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
        if let Some(ComponentAction::Add(g, op)) =
            app.component_operation_menu(ui, index, op, subject.clone(), app.subject.is_busy())
        {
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
        if let Some(edit) = app.mask_edit_mut() {
            edit.active = Some(index);
        }
        *action = Some(MaskAction::Delete);
        ui.close();
    }
}

fn start_rename(app: &mut RpeApp, index: usize) {
    let name = app.develop.working().masks[index]
        .name
        .clone()
        .unwrap_or_default();
    if let Some(edit) = app.mask_edit_mut() {
        edit.review.rename = Some((index, name));
    }
}

fn rename_field(app: &mut RpeApp, ui: &mut Ui, index: usize) {
    let Some((row, draft)) = app.mask_edit_mut().and_then(|e| e.review.rename.as_mut()) else {
        return;
    };
    if *row != index {
        return;
    }
    let mut save = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(draft)
                .hint_text("Mask name")
                .char_limit(80)
                .desired_width((ui.available_width() - 90.).max(60.)),
        );
        save = icon(ui, "Save mask name", "check").clicked();
        cancel = icon(ui, "Cancel rename", "close").clicked();
    });
    if save || cancel {
        finish_rename(app, save);
    }
}

fn finish_rename(app: &mut RpeApp, save: bool) {
    let Some((index, draft)) = app.mask_edit_mut().and_then(|e| e.review.rename.take()) else {
        return;
    };
    if save {
        if let Some(mask) = app.develop.working_mut().masks.get_mut(index) {
            let name = draft.trim();
            let new = (!name.is_empty()).then(|| name.to_owned());
            if mask.name != new {
                mask.name = new;
                app.stage_working(DevelopAction::Mask);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::app_in_develop;

    #[test]
    fn mask_name_follows_the_layer_and_blank_restores_the_geometry_label() {
        let (mut app, _) = app_in_develop();
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        app.add_geometry_mask(default_radial_geometry());
        let original = mask_kind_label(&app.develop.working().masks[1]);
        start_rename(&mut app, 1);
        app.mask_edit_mut()
            .unwrap()
            .review
            .rename
            .as_mut()
            .unwrap()
            .1 = "  Window  ".into();
        finish_rename(&mut app, true);
        app.move_mask(1, 0);
        assert_eq!(mask_kind_label(&app.develop.working().masks[0]), "Window");
        start_rename(&mut app, 0);
        app.mask_edit_mut()
            .unwrap()
            .review
            .rename
            .as_mut()
            .unwrap()
            .1
            .clear();
        finish_rename(&mut app, false);
        assert_eq!(mask_kind_label(&app.develop.working().masks[0]), "Window");
        start_rename(&mut app, 0);
        app.mask_edit_mut()
            .unwrap()
            .review
            .rename
            .as_mut()
            .unwrap()
            .1
            .clear();
        finish_rename(&mut app, true);
        assert_eq!(mask_kind_label(&app.develop.working().masks[0]), original);
    }

    #[test]
    fn hover_and_held_eye_leave_the_active_layer_in_place() {
        let (mut app, _) = app_in_develop();
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        app.add_geometry_mask(default_radial_geometry());
        let edit = app.mask_edit_mut().unwrap();
        edit.show_overlay = true;
        edit.review.hover = Some(0);
        edit.review.held = Some(0);
        assert_eq!(display_index(edit), Some(0));
        assert_eq!(edit.active, Some(1));
        let before = app.mask_before_settings().unwrap();
        assert_eq!(before.masks, app.develop.working().masks[1..]);
        let edit = app.mask_edit_mut().unwrap();
        edit.review.hover = None;
        edit.review.held = None;
        assert_eq!(display_index(edit), Some(1));
        assert!(app.mask_before_settings().is_none());
    }
}
