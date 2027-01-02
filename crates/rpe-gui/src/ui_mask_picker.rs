use super::*;
use egui::{Align, Atom, Button, Id, Layout, Response, Ui, Vec2};
pub(crate) enum Choice {
    Geometry(MaskGeometry),
    Ai(subject_select::AiTarget),
}
pub(crate) fn choices(ui: &mut Ui, has_subject: bool, subject_busy: bool) -> Option<Choice> {
    let mut choice = None;
    crate::v2::menu(ui);
    ui.set_min_width(150.0);

    for (name, geometry, option_hint) in [
        (
            "Brush",
            empty_brush_geometry(),
            "Paint this component on the photo",
        ),
        (
            "Linear",
            default_linear_geometry(),
            "Use a linear gradient component",
        ),
        (
            "Radial",
            default_radial_geometry(),
            "Use a radial gradient component",
        ),
        (
            "Rectangle",
            default_rect_geometry(),
            "Constrain the component to an axis-aligned rectangle",
        ),
    ] {
        if crate::mouse_click::clicked(&ui.button(name).on_hover_text(option_hint)) {
            choice = Some(Choice::Geometry(geometry));
            ui.close();
        }
    }
    if has_subject {
        let mut ai_menu = |ui: &mut egui::Ui, targets: &[subject_select::AiTarget]| {
            for &ai in targets {
                if ui
                    .add_enabled(!subject_busy, egui::Button::new(ai.label()))
                    .on_hover_text(ai.tooltip())
                    .clicked()
                {
                    choice = Some(Choice::Ai(ai));
                    egui::Popup::close_all(ui.ctx());
                }
            }
        };
        if v2::enabled(ui.ctx()) {
            crate::ui_progress::mask_menu(ui, |ui| {
                crate::v2::menu(ui);
                ai_menu(ui, &subject_select::AiTarget::GALLERY);
            });
        } else {
            ui.separator();
            ai_menu(ui, &subject_select::AiTarget::ALL);
        }
    }
    choice
}
fn row(ui: &mut Ui, title: &str, label: &str, active: bool, op: Option<CombineOp>) -> Response {
    ui.horizontal(|ui| {
        ui.label(title);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let id = Id::new("mask operation icon");
            let button = Button::selectable(active, (Atom::custom(id, Vec2::splat(24.)), label))
                .gap(6.)
                .atom_ui(ui);
            if let Some(rect) = button.rect(id) {
                let c = rect.center();
                if let Some(op) = op {
                    draw_operation(ui, c, op);
                } else {
                    let ink = ui.visuals().text_color();
                    ui.painter()
                        .circle_stroke(c, 8., egui::Stroke::new(1.5, ink));
                    ui.painter().add(egui::Shape::convex_polygon(
                        (0..=16)
                            .map(|i| {
                                c + Vec2::angled((i as f32 / 16. - 0.5) * std::f32::consts::PI) * 7.
                            })
                            .collect(),
                        ink,
                        egui::Stroke::NONE,
                    ));
                }
            }
            button.response
        })
        .inner
    })
    .inner
}
pub(super) fn operation_button(ui: &mut Ui, op: CombineOp) -> Response {
    let caption = match op {
        CombineOp::Add => "Include area",
        CombineOp::Subtract => "Exclude area",
        CombineOp::Intersect => "Keep overlap",
    };
    row(ui, caption, combine_op_label(op), false, Some(op))
}
pub(crate) fn invert_button(ui: &mut Ui, inverted: bool) -> bool {
    row(
        ui,
        "Mask coverage",
        if inverted { "Undo inversion" } else { "Invert" },
        inverted,
        None,
    )
    .on_hover_text("Swap the included and excluded areas")
    .clicked()
}
