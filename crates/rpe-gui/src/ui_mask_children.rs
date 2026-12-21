//! Component rows live directly under their parent. The render engine ignores the
//! first operator, so the base always behaves as Add when moved elsewhere.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Child(usize, usize);

#[derive(Clone, Copy)]
pub(super) enum Command {
    Select(Child),
    Remove(Child),
    Move(Child, usize),
    Cycle(Child),
}

pub(super) fn rows(app: &mut RpeApp, ui: &mut Ui, index: usize, command: &mut Option<Command>) {
    let count = app.develop.working().masks[index].components.len();
    if count < 2 {
        return;
    }
    for c in 0..count {
        ui.push_id(("component", c), |ui| {
            ui.horizontal(|ui| {
                ui.add_space(18.);
                let child = Child(index, c);
                let component = &app.develop.working().masks[index].components[c];
                let name = geometry_label(&component.geometry);
                let op = if c == 0 { CombineOp::Add } else { component.op };
                let selected = app.active_mask_component() == Some((index, c));
                let (rect, thumb) =
                    ui.allocate_exact_size(egui::vec2(40., 30.), egui::Sense::click_and_drag());
                overlay::thumbnail_for(app, ui, index, Some(c), rect);
                if selected || thumb.hovered() {
                    ui.painter().rect_stroke(
                        rect.expand(1.),
                        5,
                        (1.5, ui.visuals().strong_text_color()),
                        egui::StrokeKind::Inside,
                    );
                }
                thumb.dnd_set_drag_payload(child);
                if thumb.dragged() {
                    if let Some(pos) = ui.ctx().pointer_interact_pos() {
                        let ghost = egui::Rect::from_center_size(pos, rect.size());
                        let mut ghost_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .layer_id(egui::LayerId::new(egui::Order::Tooltip, thumb.id))
                                .max_rect(ghost),
                        );
                        ghost_ui.set_clip_rect(ui.ctx().content_rect());
                        overlay::thumbnail_for(app, &ghost_ui, index, Some(c), ghost);
                    }
                }
                thumb.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        true,
                        selected,
                        format!("Select {name} component {}", c + 1),
                    )
                });
                if thumb
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text("Select this component or drag the thumbnail to another mask")
                    .clicked()
                {
                    *command = Some(Command::Select(child));
                }
                let op_button = ui.add_enabled(
                    c != 0,
                    egui::Button::new(" ").min_size(egui::vec2(38., 32.)),
                );
                crate::app_mask::draw_operation(ui, op_button.rect.center(), op);
                let hint = match (c, op) {
                    (0, _) => "Base component",
                    (_, CombineOp::Add) => "Add. Click to subtract instead.",
                    (_, CombineOp::Subtract) => "Subtract. Click to intersect instead.",
                    (_, CombineOp::Intersect) => "Intersect. Click to add instead.",
                };
                if op_button
                    .on_hover_text(hint)
                    .on_disabled_hover_text(hint)
                    .clicked()
                {
                    *command = Some(Command::Cycle(child));
                }
                let label = ui.add(
                    egui::Label::new(name)
                        .truncate()
                        .sense(egui::Sense::click()),
                );
                if label
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    *command = Some(Command::Select(child));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon(ui, &format!("Remove {name} component {}", c + 1), "close").clicked() {
                        *command = Some(Command::Remove(child));
                    }
                });
            });
        });
    }
}

pub(super) fn drop_zone(
    ui: &Ui,
    group: &egui::Response,
    target: usize,
    command: &mut Option<Command>,
) {
    if let Some(source) = group.dnd_hover_payload::<Child>() {
        if source.0 != target {
            ui.painter().rect_stroke(
                group.rect,
                7,
                (2., ui.visuals().selection.stroke.color),
                egui::StrokeKind::Inside,
            );
            if let Some(source) = group.dnd_release_payload::<Child>() {
                *command = Some(Command::Move(*source, target));
            }
        }
    }
}

pub(super) fn apply(app: &mut RpeApp, command: Command) {
    let Child(i, c) = match command {
        Command::Select(child)
        | Command::Cycle(child)
        | Command::Remove(child)
        | Command::Move(child, _) => child,
    };
    app.enter_mask_mode();
    let masks = &mut app.develop.working_mut().masks;
    if masks
        .get(i)
        .is_none_or(|m| m.components.len() < 2 || c >= m.components.len())
    {
        return;
    }
    let (target, component) = match command {
        Command::Select(_) => (i, c),
        Command::Cycle(_) => {
            if c == 0 {
                return;
            }
            let op = &mut masks[i].components[c].op;
            *op = match *op {
                CombineOp::Add => CombineOp::Subtract,
                CombineOp::Subtract => CombineOp::Intersect,
                CombineOp::Intersect => CombineOp::Add,
            };
            (i, c)
        }
        Command::Move(_, to) => {
            if i == to || to >= masks.len() {
                return;
            }
            let mut moved = masks[i].components.remove(c);
            if c == 0 {
                moved.op = CombineOp::Add;
                masks[i].components[0].op = CombineOp::Add;
            }
            masks[to].components.push(moved);
            (to, masks[to].components.len() - 1)
        }
        Command::Remove(_) => {
            masks[i].components.remove(c);
            if c == 0 {
                masks[i].components[0].op = CombineOp::Add;
            }
            (i, c.saturating_sub(1))
        }
    };
    if let Some(edit) = app.mask_edit_mut() {
        edit.active = Some(target);
        edit.active_component = component;
        edit.handle_drag = None;
        edit.body_drag = None;
        edit.show_overlay = true;
        edit.preview_before = false;
        edit.overlay = None;
        edit.review.rename = None;
    }
    if !matches!(command, Command::Select(_)) {
        app.stage_working(DevelopAction::Mask);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enter_finishes_masking_without_dropping_the_recipe() {
        let (mut app, _) = crate::smoke_helpers::app_in_develop();
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        let expected = app.develop.working().to_json().unwrap();
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| app.handle_keys(ui.ctx()),
            app,
        );
        harness.key_press(egui::Key::Enter);
        harness.step();
        assert!(harness.state().mask_edit().is_none());
        assert_eq!(
            harness.state().develop.working().to_json().unwrap(),
            expected
        );
    }

    #[test]
    fn component_rows_select_and_remove_independently() {
        use egui_kittest::{kittest::Queryable, Harness};
        let (mut app, _) = crate::smoke_helpers::app_in_develop();
        app.enter_mask_mode();
        app.add_geometry_mask(default_linear_geometry());
        app.add_component(default_radial_geometry(), CombineOp::Subtract);
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("gallery"), true));
                app.mask_sections(ui, true, true);
            },
            app,
        );
        h.set_size(egui::vec2(420., 900.));
        h.run_steps(4);
        let base = geometry_label(&default_linear_geometry());
        h.get_by_label(&format!("Select {base} component 1"))
            .click();
        h.run_steps(3);
        assert_eq!(h.state().active_mask_component(), Some((0, 0)));
        let child = geometry_label(&default_radial_geometry());
        h.get_by_label(&format!("Remove {child} component 2"))
            .click();
        h.run_steps(3);
        assert_eq!(h.state().develop.working().masks[0].components.len(), 1);
    }

    #[test]
    fn transfers_keep_operation_and_anchor_without_replacing_parent_edits() {
        for op in [CombineOp::Add, CombineOp::Subtract, CombineOp::Intersect] {
            let (mut app, _) = crate::smoke_helpers::app_in_develop();
            app.enter_mask_mode();
            app.add_geometry_mask(default_linear_geometry());
            app.add_component(default_radial_geometry(), op);
            app.add_geometry_mask(default_rect_geometry());
            app.develop.working_mut().masks[1].opacity = 0.4;
            let original = app.develop.working().masks[0].components[1].clone();
            apply(&mut app, Command::Move(Child(0, 1), 1));
            let masks = &app.develop.working().masks;
            assert_eq!(masks[0].components.len(), 1);
            assert_eq!(masks[1].components[1], original);
            assert_eq!(masks[1].opacity, 0.4);
            assert_eq!(app.active_mask_component(), Some((1, 1)));
            apply(&mut app, Command::Remove(Child(1, 0)));
            assert_eq!(
                app.develop.working().masks[1].components[0].op,
                CombineOp::Add
            );
            apply(&mut app, Command::Move(Child(1, 0), 0));
            assert_eq!(app.develop.working().masks[1].components.len(), 1);
        }
    }
}
