//! Shared geometry keeps icons independent of the installed symbol fonts.
use egui::{vec2, Color32, Id, Rect, Response, Shape, Stroke, StrokeKind, Ui, Vec2};

pub(crate) fn icon(ui: &mut Ui, label: &str, glyph: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    let p = ui.painter();
    let lit = ui
        .ctx()
        .animate_bool_with_time(r.id, r.hovered() || r.has_focus(), 0.11);
    let c = rect.center();
    let active = r.is_pointer_button_down_on() || glyph == "unpin";
    let ink = if glyph == "trash" {
        Color32::from_rgb(255, 126, 124)
    } else {
        Color32::from_gray(246)
    };
    let glass = if active { 62 } else { 18 + (lit * 25.) as u8 };
    p.circle_filled(c, 16., Color32::from_black_alpha(86));
    p.circle_filled(c, 16., Color32::from_white_alpha(glass));
    p.circle_stroke(
        c,
        15.5,
        Stroke::new(
            if r.has_focus() { 2. } else { 1. },
            if r.has_focus() {
                ink
            } else {
                Color32::from_white_alpha(glass + 27)
            },
        ),
    );
    if let Some(pos) = ui
        .ctx()
        .pointer_hover_pos()
        .filter(|a| a.distance(c) < 130.)
    {
        let d = pos - c;
        let intensity = (1. - d.length() / 130.).powi(2);
        let arc = (-8..=8)
            .map(|i| c + Vec2::angled(d.angle() + i as f32 * 0.108) * 15.45)
            .collect();
        p.add(Shape::line(
            arc,
            Stroke::new(1.4, Color32::from_white_alpha((155. * intensity) as u8)),
        ));
    }
    let scale = if active { 0.93 } else { 1. };
    let pt = |x: f32, y: f32| c + vec2(x, y) * scale;
    let stroke = Stroke::new(1.7, ink);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    match glyph {
        "prev" | "next" => {
            let d = if glyph == "prev" { 1. } else { -1. };
            line(&[(3. * d, -6.), (-3. * d, 0.), (3. * d, 6.)]);
        }
        "plus" => {
            line(&[(-7., 0.), (7., 0.)]);
            line(&[(0., -7.), (0., 7.)]);
        }
        "close" => {
            line(&[(-5., -5.), (5., 5.)]);
            line(&[(-5., 5.), (5., -5.)]);
        }
        "pin" | "unpin" => {
            line(&[(0., -7.), (7., 0.)]);
            line(&[
                (1., -6.),
                (-3., -2.),
                (-6., -2.),
                (2., 6.),
                (2., 3.),
                (6., -1.),
            ]);
            line(&[(-2., 2.), (-7., 7.)]);
            if glyph == "unpin" {
                line(&[(-7., -7.), (7., 7.)]);
            }
        }
        "trash" => {
            line(&[(-7., -4.), (7., -4.)]);
            line(&[(-2., -7.), (2., -7.)]);
            line(&[(-5., -3.), (-4., 7.), (4., 7.), (5., -3.)]);
        }
        "pencil" => {
            line(&[
                (-7., 7.),
                (-6., 3.),
                (4., -7.),
                (7., -4.),
                (-3., 6.),
                (-7., 7.),
            ]);
            line(&[(2., -5.), (5., -2.)]);
        }
        "restore" => {
            let arc = (0..=20)
                .map(|i| c + Vec2::angled(-2.7 + i as f32 * 0.25) * 6.)
                .collect();
            p.add(Shape::line(arc, stroke));
            line(&[(-6., -7.), (-6., -2.), (-1., -2.)]);
        }
        "compare" => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(16., 12.)),
                2,
                stroke,
                StrokeKind::Middle,
            );
            line(&[(0., -8.), (0., 8.)]);
        }
        _ => {
            for y in [-4., 0., 4.] {
                line(&[(-7., y), (7., y)]);
            }
        }
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

pub(crate) fn menu(ui: &mut Ui) {
    if !super::enabled(ui.ctx()) {
        return;
    }
    ui.spacing_mut().button_padding = vec2(12., 5.);
    ui.spacing_mut().item_spacing = vec2(6., 3.);
    ui.spacing_mut().interact_size.y = 33.;
    let layer = ui.layer_id();
    if let Some(rect) = ui.ctx().memory(|m| m.area_rect(layer.id)) {
        crate::v2_glass::surface(ui, rect.shrink(1.), 17);
    }
    let id = layer.id.with("menu entrance");
    let now = ui.input(|i| i.time);
    let pass = ui.ctx().cumulative_pass_nr();
    let start = ui.data_mut(|d| {
        let last = d.get_temp_mut_or_insert_with(id, || (pass, now));
        if pass > last.0 + 1 {
            last.1 = now;
        }
        last.0 = pass;
        last.1
    });
    let t = ((now - start) / 0.12).clamp(0., 1.) as f32;
    if t < 1. {
        ui.multiply_opacity(1. - (1. - t).powi(3));
        ui.ctx().request_repaint();
    }
}

/// Keep the selection visible while the highlight moves between actual laid-out cells.
pub(crate) fn segment<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    current: T,
    choices: &[(T, &str)],
) -> Option<T> {
    let bg = ui.painter().add(Shape::Noop);
    let mut clicked = None;
    let mut target = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        for &(value, label) in choices {
            let r = ui.add(egui::Button::new(label).frame(false));
            r.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    value == current,
                    label,
                )
            });
            if r.has_focus() {
                ui.painter().rect_stroke(
                    r.rect,
                    18,
                    Stroke::new(1.5, Color32::WHITE),
                    StrokeKind::Inside,
                );
            }
            if value == current {
                target = Some(r.rect);
            }
            if r.clicked() {
                clicked = Some(value);
            }
        }
    });
    if let Some(rect) = target {
        let lerp = |k, v| ui.ctx().animate_value_with_time(id.with(k), v, 0.155);
        let r = Rect::from_min_size(
            egui::pos2(lerp(0, rect.min.x), lerp(1, rect.min.y)),
            vec2(lerp(2, rect.width()), rect.height()),
        );
        ui.painter()
            .set(bg, Shape::rect_filled(r, 20, Color32::from_white_alpha(39)));
    }
    clicked
}
