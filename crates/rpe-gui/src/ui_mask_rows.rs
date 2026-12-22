//! Gallery mask navigator. The selected layer stays the edit target during
//! hover previews and while the eye temporarily bypasses a different layer.
use super::*;
use crate::v2::{icon, toggle};
use egui::{RichText, Ui};

#[path = "ui_mask_children.rs"]
mod children;
type Subject = Option<(AssetId, PathBuf)>;

pub(super) fn list(
    app: &mut RpeApp,
    ui: &mut Ui,
    active: Option<usize>,
    editor: bool,
    subject: &Subject,
    action: &mut Option<MaskAction>,
) {
    if let Some(add) = ui
        .ctx()
        .data(|d| d.get_temp::<egui::Id>(egui::Id::new("mask-add-anchor")))
        .and_then(|id| ui.ctx().read_response(id))
    {
        egui::Popup::menu(&add).show(|ui| {
            use crate::app_mask::{choices, Choice};
            match choices(ui, subject.is_some(), app.subject.is_busy()) {
                Some(Choice::Geometry(geometry)) => {
                    *action = Some(MaskAction::AddGeometry(geometry))
                }
                Some(Choice::Ai(ai)) => {
                    if let Some((asset, path)) = subject {
                        app.enter_mask_mode();
                        app.subject_error = None;
                        app.subject.start(
                            ui.ctx(),
                            (path.clone(), app.asset(*asset).map_or(0, |a| a.frame_index)),
                            app.session.catalog.path(),
                            app.develop.working().clone(),
                            subject_select::SubjectTarget {
                                asset: *asset,
                                kind: subject_select::SubjectTargetKind::NewMask,
                                op: CombineOp::Add,
                                ai,
                                anchor: app.develop.working().crop.unwrap_or_default(),
                            },
                        );
                    }
                }
                None => {}
            }
        });
    }
    if let Some(err) = &app.subject_error {
        ui.colored_label(ui.visuals().error_fg_color, err);
    }
    let count = app.develop.working().masks.len();
    if count == 0 {
        ui.weak("Use + to add a mask.");
    }
    let mut hover = None;
    let key = ui.id().with((
        "mask-delete",
        app.session.active_id(),
        app.develop.working_version,
        count,
    ));
    let mut pending = ui.data(|d| d.get_temp::<usize>(key));
    let drag_id = key.with("reorder");
    let mut drag = ui.data(|d| d.get_temp::<usize>(drag_id));
    let mut target = None;
    let mut child = None;
    let pointer = ui.ctx().pointer_latest_pos();
    let editing = active.filter(|&i| i < count && editor && app.mask_edit().is_some());
    let available = ui.available_height();
    let list_height = if editing.is_some() {
        available * 0.46
    } else {
        available - ui.spacing().interact_size.y - ui.spacing().item_spacing.y
    };
    ui.spacing_mut().scroll.floating_allocated_width = 0.;
    egui::ScrollArea::vertical()
        .id_salt("mask list")
        .auto_shrink([false, true])
        .max_height(list_height.max(48.))
        .show(ui, |ui| {
            crate::v2::scroll_inset(ui);
            for index in 0..count {
                let selected = active == Some(index) && app.mask_edit().is_some();
                let mask = &app.develop.working().masks[index];
                let title = format!("{} · {}", index + 1, mask_kind_label(mask));
                let group = ui.push_id(index, |ui| {
                    let row = ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.;
                        ui.set_min_height(40.);
                        ui.spacing_mut().interact_size.y = 34.;
                        let (rect, thumb) = ui.allocate_exact_size(
                            egui::vec2(48., 36.),
                            egui::Sense::click_and_drag(),
                        );
                        overlay::thumbnail(app, ui, index, rect);
                        if thumb.drag_started() {
                            drag = Some(index);
                        }
                        if thumb.dragged() {
                            let offset = thumb.drag_delta();
                            if let Some(pos) = pointer {
                                let ghost =
                                    egui::Rect::from_center_size(pos + offset * 0.1, rect.size());
                                let mut ghost_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .layer_id(egui::LayerId::new(
                                            egui::Order::Tooltip,
                                            thumb.id,
                                        ))
                                        .max_rect(ghost),
                                );
                                ghost_ui.set_opacity(0.85);
                                overlay::thumbnail(app, &ghost_ui, index, ghost);
                            }
                        }
                        let glow = ui.ctx().animate_bool_with_time(
                            thumb.id.with("highlight"),
                            thumb.hovered() || selected,
                            if crate::v2::motion(ui.ctx()) {
                                0.12
                            } else {
                                0.
                            },
                        );
                        ui.painter().rect_stroke(
                            rect.expand(1.),
                            6,
                            (1.5, ui.visuals().strong_text_color().gamma_multiply(glow)),
                            egui::StrokeKind::Inside,
                        );
                        let thumb = thumb
                            .on_hover_cursor(egui::CursorIcon::Grab)
                            .on_hover_text("Select mask or drag to reorder");
                        thumb.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                true,
                                selected,
                                format!("Select {title}"),
                            )
                        });
                        let clicked = thumb.clicked();
                        thumb
                            .context_menu(|ui| menu(app, ui, index, subject, action, &mut pending));
                        if clicked {
                            if selected {
                                app.exit_mask_mode();
                            } else {
                                *action = Some(MaskAction::Select(index));
                            }
                        }
                        let renaming = app.mask_edit().is_some_and(|e| {
                            e.review.rename_child.is_none()
                                && e.review.rename.as_ref().is_some_and(|r| r.0 == index)
                        });
                        if renaming {
                            rename_field(app, ui, index);
                            return;
                        }
                        if pending == Some(index) {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if icon(ui, "Cancel deletion", "close").clicked() {
                                        pending = None;
                                    }
                                    if icon(ui, "Confirm deletion", "check").clicked() {
                                        delete(app, index, action);
                                        pending = None;
                                    }
                                    ui.colored_label(ui.visuals().error_fg_color, "Delete mask?");
                                },
                            );
                            return;
                        }
                        let label = ui
                            .add_sized(
                                [(ui.available_width() - 74.).max(36.), 34.],
                                egui::Button::selectable(selected, title.clone()).truncate(),
                            )
                            .on_hover_text("Rename mask");
                        label
                            .context_menu(|ui| menu(app, ui, index, subject, action, &mut pending));
                        if label.clicked() {
                            start_rename(app, index);
                        }
                        eye_button(app, ui, index, None);
                        if icon(
                            ui,
                            &format!("Delete mask {} and its adjustments", index + 1),
                            "remove",
                        )
                        .clicked()
                        {
                            pending = Some(index);
                        }
                    });
                    if row.response.contains_pointer() {
                        hover = Some(index);
                    }
                    if let (Some(from), Some(pos)) = (drag, pointer) {
                        let r = row
                            .response
                            .rect
                            .expand2(egui::vec2(0., ui.spacing().item_spacing.y / 2.));
                        let over = r.contains(pos);
                        if over {
                            target = Some(index);
                        }
                        let t = ui.ctx().animate_bool_with_time(
                            ui.id().with(("drop", index)),
                            over,
                            if crate::v2::motion(ui.ctx()) {
                                0.12
                            } else {
                                0.
                            },
                        );
                        if from != index {
                            ui.painter().hline(
                                r.x_range(),
                                if from < index { r.bottom() } else { r.top() },
                                (2., ui.visuals().selection.stroke.color.gamma_multiply(t)),
                            );
                        }
                    }
                    children::rows(app, ui, index, &mut child);
                });
                children::drop_zone(ui, &group.response, index, &mut child);
            }
        });
    if let Some(from) = drag {
        if ui.input(|i| i.pointer.primary_released()) {
            if let Some(to) = target.filter(|to| *to != from) {
                *action = Some(MaskAction::Move(from, to));
            }
        } else if ui.input(|i| i.pointer.primary_down()) {
            ui.data_mut(|d| d.insert_temp(drag_id, from));
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            ui.data_mut(|d| d.remove::<usize>(drag_id));
        }
    }
    ui.data_mut(|d| {
        if let Some(i) = pending.filter(|_| action.is_none()) {
            d.insert_temp(key, i);
        } else {
            d.remove::<usize>(key);
        }
    });
    let mut enabled = app.mask_edit().is_none_or(|e| e.show_overlay);
    if ui
        .add_enabled_ui(count > 0, |ui| toggle(ui, &mut enabled, "Show coverage"))
        .inner
        .changed()
    {
        app.enter_mask_mode();
        if let Some(edit) = app.mask_edit_mut() {
            edit.show_overlay = enabled;
        }
    }
    if let Some(index) = editing {
        egui::ScrollArea::vertical()
            .id_salt("mask settings")
            .auto_shrink([false, true])
            .max_height(ui.available_height().max(64.))
            .show(ui, |ui| {
                crate::v2::scroll_inset(ui);
                app.masking_active_mask_editor(ui, index, subject, app.subject.is_busy(), action);
            });
    }
    if let Some(command) = child {
        children::apply(app, command);
    }
    if let Some(edit) = app.mask_edit_mut() {
        if edit.review.hover != hover {
            ui.ctx().request_repaint();
        }
        edit.review.hover = hover;
        edit.review.pass = ui.ctx().cumulative_pass_nr();
        if action.is_some() {
            edit.review.rename = None;
            edit.review.hover = None;
            edit.preview_before = false;
        }
    }
}

fn eye_button(app: &mut RpeApp, ui: &mut Ui, index: usize, component: Option<usize>) {
    let key = egui::Id::new("mask eye preview");
    let opacity = ui.opacity();
    let target = Some((index, component));
    if app.preview_state.mask_peek == target {
        ui.set_opacity(1.);
    }
    let mut label = format!("Hold to hide mask {}", index + 1);
    if let Some(c) = component {
        label.push_str(&format!(" component {}", c + 1));
    }
    let eye = icon(ui, &label, "eye");
    ui.set_opacity(opacity);
    if eye.is_pointer_button_down_on() {
        let pass = ui.ctx().cumulative_pass_nr();
        ui.data_mut(|d| {
            d.insert_temp(key, index);
            d.insert_temp(egui::Id::new("mask eye frame"), pass);
        });
        if app.preview_state.mask_peek != target {
            ui.ctx().request_repaint();
        }
        app.preview_state.mask_peek = target;
    }
}

fn invert(app: &mut RpeApp, index: usize) {
    let mask = &mut app.develop.working_mut().masks[index];
    mask.invert = !mask.invert;
    app.stage_working(DevelopAction::Mask);
}

#[path = "ui_mask_menu.rs"]
mod actions;
#[cfg(test)]
use actions::finish_rename;
use actions::{menu, rename_field, start_rename};

fn delete(app: &mut RpeApp, index: usize, action: &mut Option<MaskAction>) {
    app.enter_mask_mode();
    if let Some(edit) = app.mask_edit_mut() {
        edit.active = Some(index);
        *action = Some(MaskAction::Delete);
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
    fn eye_button_does_not_open_mask_properties() {
        use egui_kittest::{kittest::Queryable, Harness};
        let (mut app, _) = app_in_develop();
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        app.add_component(default_radial_geometry(), CombineOp::Intersect);
        app.exit_mask_mode();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("gallery"), true));
                overlay::prepare(app, ui.ctx());
                app.mask_sections(ui, true, true);
            },
            app,
        );
        h.set_size(egui::vec2(420., 700.));
        h.run_steps(3);
        for label in ["Hold to hide mask 1", "Hold to hide mask 1 component 2"] {
            h.get_by_label(label).click();
            h.run_steps(3);
            assert!(h.state().mask_edit().is_none());
            assert!(h.state().preview_state.mask_peek.is_none());
        }
    }

    #[test]
    fn deleting_a_mask_requires_confirmation() {
        use egui_kittest::{kittest::Queryable, Harness};
        let (mut app, _) = app_in_develop();
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("gallery"), true));
                app.mask_sections(ui, true, true);
            },
            app,
        );
        h.set_size(egui::vec2(360., 800.));
        h.run_steps(5);
        for (choice, remaining) in [("Cancel deletion", 1), ("Confirm deletion", 0)] {
            h.get_by_label("Delete mask 1 and its adjustments").click();
            h.run_steps(4);
            assert_eq!(h.state().develop.working().masks.len(), 1);
            h.get_by_label(choice).click();
            h.run_steps(4);
            assert_eq!(h.state().develop.working().masks.len(), remaining);
        }
    }

    #[test]
    fn cancel_draft_keeps_mask_editing_active() {
        let (mut app, _) = app_in_develop();
        app.add_geometry_mask(default_linear_geometry());
        start_rename(&mut app, 0);
        assert!(super::super::cancel_rename(&mut app));
        assert!(!super::super::cancel_rename(&mut app));
        assert_eq!(app.mask_edit().unwrap().active, Some(0));
        assert!(app.develop.working().masks[0].name.is_none());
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
        assert_eq!(display_index(edit), Some(0));
        assert_eq!(edit.active, Some(1));
        app.preview_state.mask_peek = Some((0, None));
        let before = app.mask_before_settings().unwrap();
        assert_eq!(before.masks, app.develop.working().masks[1..]);
        let edit = app.mask_edit_mut().unwrap();
        edit.review.hover = None;
        assert_eq!(display_index(edit), Some(1));
        app.preview_state.mask_peek = None;
        assert!(app.mask_before_settings().is_none());
    }
}
