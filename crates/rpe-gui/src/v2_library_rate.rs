//! One compact row. Names and selected states remain available to assistive
//! technology even where the visual affordance is just a star or a swatch.
use super::*;
use egui::{vec2, Color32, Rect, Shape, Stroke, Ui};

fn control(
    ui: &mut Ui,
    width: f32,
    name: &str,
    on: bool,
    draw: impl FnOnce(&egui::Painter, Rect, Color32),
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), on, name)
    });
    let color = if on || response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    if response.has_focus() || response.hovered() {
        ui.painter()
            .rect_filled(rect, 6, color.gamma_multiply(0.11));
        if response.has_focus() {
            ui.painter()
                .rect_stroke(rect, 6, (1., color), egui::StrokeKind::Inside);
        }
    }
    draw(ui.painter(), rect, color);
    response.on_hover_text(name).clicked()
}

fn star(p: &egui::Painter, r: Rect, c: Color32, filled: bool) {
    let center = r.center();
    if !filled {
        p.circle_filled(center, 2.7, c);
        return;
    }
    let points: Vec<_> = (0..10)
        .map(|i| {
            let angle = (i as f32 * 0.2 - 0.5) * std::f32::consts::PI;
            center + egui::Vec2::angled(angle) * if i % 2 == 0 { 9.5 } else { 4.6 }
        })
        .collect();
    for i in (0..10).step_by(2) {
        p.add(Shape::convex_polygon(
            vec![
                points[(i + 9) % 10],
                points[i],
                points[(i + 1) % 10],
                center,
            ],
            c,
            Stroke::NONE,
        ));
    }
}

fn flags(ui: &mut Ui, width: f32, current: Flag, action: &mut Option<Action>) {
    for (flag, label) in [
        (Flag::Pick, "Pick"),
        (Flag::Reject, "Reject"),
        (Flag::Unflagged, "Unflag"),
    ] {
        let on = current == flag;
        if control(ui, width, label, on, |p, r, c| {
            let center = r.center();
            if on {
                p.circle_filled(center, 12., c.gamma_multiply(0.15));
            }
            let stroke = (1.9, c);
            match flag {
                Flag::Pick => {
                    p.add(Shape::line(
                        vec![
                            center + vec2(-6., 0.),
                            center + vec2(-2., 4.),
                            center + vec2(6., -5.),
                        ],
                        stroke,
                    ));
                }
                Flag::Reject => {
                    for d in [-5., 5.] {
                        p.line_segment([center - vec2(d, 5.), center + vec2(d, 5.)], stroke);
                    }
                }
                Flag::Unflagged => {
                    p.line_segment([center - vec2(6., 0.), center + vec2(6., 0.)], stroke);
                }
            }
        }) {
            *action = Some(Action::Flag(flag));
        }
    }
}
fn swatches(ui: &mut Ui, width: f32, current: ColorLabel, action: &mut Option<Action>) {
    for (label, text) in LABELS.into_iter().take(5) {
        let on = current == label;
        if control(ui, width, text, on, |p, r, c| {
            p.circle_filled(r.center(), 6., label_color(label));
            if on {
                p.circle_stroke(r.center(), 9., (1.6, c));
            }
        }) {
            *action = Some(Action::Label(label));
        }
    }
}

fn options(app: &mut RpeApp, ui: &mut Ui, active: AssetId) {
    crate::v2::menu(ui);
    let order = app.review.order(app);
    if let Some(i) = order.iter().position(|id| *id == active) {
        ui.label(format!("{} of {}", i + 1, order.len()));
    }
    if app.review.queue.is_empty() {
        if ui
            .add_enabled(order.contains(&active), egui::Button::new("Start review"))
            .clicked()
        {
            app.review.queue = order;
            app.session.select_single(active);
        }
    } else {
        ui.checkbox(&mut app.review.advance, "Auto-advance");
        if ui
            .add_enabled(
                !app.review.undo.is_empty(),
                egui::Button::new("Undo decision"),
            )
            .clicked()
        {
            undo(app);
            ui.close();
        }
        if ui.button("Finish review").clicked() {
            app.review.finish();
            ui.close();
        }
    }
}

pub(in crate::v2_library) fn evaluate(app: &mut RpeApp, ui: &mut Ui) {
    let Some(active) = app.session.active_id() else {
        return;
    };
    let Some(asset) = app.asset(active) else {
        return;
    };
    let (rating, flag, label) = (asset.cull.rating, asset.cull.flag, asset.cull.label);
    let mut action = None;
    let mut delta = 0;
    let multi = app.session.selection_len() > 1;
    ui.spacing_mut().item_spacing.x = 1.;
    ui.spacing_mut().button_padding.x = 4.;
    ui.spacing_mut().interact_size.y = 36.;
    let w = ui.available_width();
    let compact = w < 444. || multi;
    let narrow = w < 312.;
    let count = if narrow {
        5.
    } else if compact {
        8.
    } else {
        13.
    };
    let spacing = if w > 440. { 14. } else { 8. };
    let reserve = spacing
        * (if narrow {
            1.
        } else if compact {
            2.
        } else {
            3.
        });
    let width = ((w - reserve - 116. - if multi { 42. } else { 0. }) / count).clamp(18., 32.);
    ui.horizontal(|ui| {
        if crate::v2::icon(ui, "Previous", "prev").clicked() {
            delta = -1;
        }
        if multi {
            ui.label(format!("×{}", app.session.selection_len()))
                .on_hover_text("Apply to all selected photos");
        }
        for n in 1..=5 {
            let on = n <= rating;
            if control(ui, width, &format!("{n}★"), on, |p, r, c| {
                star(p, r, c, on)
            }) {
                action = Some(Action::Rate(n));
            }
        }
        if !narrow {
            divider(ui, spacing);
            flags(ui, width, flag, &mut action);
        }
        if !compact {
            divider(ui, spacing);
            swatches(ui, width, label, &mut action);
        }
        divider(ui, spacing);
        ui.menu_button("…", |ui| {
            if narrow {
                ui.horizontal(|ui| flags(ui, 32., flag, &mut action));
            }
            if compact {
                ui.horizontal(|ui| swatches(ui, 32., label, &mut action));
            }
            options(app, ui, active);
        })
        .response
        .on_hover_text("Review options");
        if crate::v2::icon(ui, "Next", "next").clicked() {
            delta = 1;
        }
    });
    if let Some(action) = action {
        if !review_action(app, action) {
            apply(app, action);
        }
    }
    if delta != 0 {
        if let Some(id) = neighbor(&app.review.order(app), active, delta) {
            app.session.select_single(id);
        }
    }
}

fn divider(ui: &mut Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.), egui::Sense::hover());
    let delta = vec2(0., 10.);
    ui.painter().line_segment(
        [rect.center() - delta, rect.center() + delta],
        (1., ui.visuals().text_color().gamma_multiply(0.33)),
    );
}
