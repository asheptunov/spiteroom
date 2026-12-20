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
    let radius = 16.
        + if super::motion(ui.ctx()) {
            1.8 * lit
        } else {
            0.
        };
    let ink = if super::light(ui.ctx()) && glyph != "trash" {
        Color32::from_gray(35)
    } else {
        ink
    };
    let glass = if active { 80 } else { 26 + (lit * 40.) as u8 };
    if let Some(bg) = crate::v2_glass::frost::backdrop(
        ui.ctx(),
        Rect::from_center_size(c, Vec2::splat(2. * radius)),
        19,
        1.,
    ) {
        p.add(bg);
    }
    p.circle_filled(c, radius, super::glass_color(ui.ctx(), 175));
    p.circle_filled(c, radius, Color32::from_white_alpha(glass));
    p.circle_stroke(
        c,
        radius,
        Stroke::new(
            if r.has_focus() { 2. } else { 1. },
            if r.has_focus() {
                ink
            } else {
                Color32::from_white_alpha(glass + 28)
            },
        ),
    );
    if let Some(pos) = ui.ctx().pointer_hover_pos() {
        let d = pos - c + vec2(-4., -9.);
        let intensity = (1. - pos.distance(c) / 170.).max(0.).powi(2);
        if intensity > 0.01 {
            let point = |i: i32| c + Vec2::angled(d.angle() + i as f32 * 0.088) * radius;
            let peak = point(0);
            p.add(Shape::line(
                (-18..=18).map(point).collect(),
                egui::epaint::PathStroke::new_uv(1.6, move |_, pt| {
                    Color32::from_white_alpha(205).gamma_multiply(
                        intensity * (1. - pt.distance(peak) / (radius * 1.42)).max(0.).powi(2),
                    )
                }),
            ));
        }
    }
    let scale = if active { 0.93 } else { radius / 16. };
    let pt = |x: f32, y: f32| c + vec2(x, y) * scale;
    let stroke = Stroke::new(1.7, ink);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    match glyph {
        "rows" | "columns" => {
            for sign in [-1., 1.] {
                let (delta, size) = if glyph == "rows" {
                    (vec2(0., sign * 4.), vec2(16., 6.))
                } else {
                    (vec2(sign * 4., 0.), vec2(6., 16.))
                };
                p.rect_stroke(
                    Rect::from_center_size(c + delta, size),
                    1,
                    stroke,
                    StrokeKind::Inside,
                );
            }
        }
        "copy" => {
            line(&[(-4., 3.), (-7., 3.), (-7., -8.), (3., -8.), (3., -5.)]);
            p.rect_stroke(
                Rect::from_center_size(c + vec2(2., 2.), vec2(10., 12.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
        }
        "download" => {
            line(&[(0., -8.), (0., 3.)]);
            line(&[(-5., -2.), (0., 3.), (5., -2.)]);
            line(&[(-7., 7.), (7., 7.)]);
        }
        "dropper" => {
            line(&[
                (-8., 8.),
                (-6., 3.),
                (3., -6.),
                (6., -3.),
                (-3., 6.),
                (-8., 8.),
            ]);
            line(&[(0., -6.), (6., 0.)]);
            p.line_segment([c + vec2(4., -4.), c + vec2(7., -7.)], Stroke::new(4., ink));
        }
        "refresh" | "retry" => {
            p.add(Shape::line(
                (0..=28)
                    .map(|i| c + Vec2::angled(0.25 + i as f32 * 0.185) * 7.)
                    .collect(),
                stroke,
            ));
            line(&[(0., -4.), (5., -4.), (5., -9.)]);
        }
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
        "check" => line(&[(-7., 0.), (-2., 5.), (7., -6.)]),
        "up" => line(&[(-6., 3.), (0., -3.), (6., 3.)]),
        "down" => line(&[(-6., -3.), (0., 3.), (6., -3.)]),
        "eye" => {
            for sign in [-1., 1.] {
                line(
                    &(0..=24)
                        .map(|i| {
                            let t = i as f32 / 12. - 1.;
                            (9. * t, sign * 5.6 * (1. - t * t))
                        })
                        .collect::<Vec<_>>(),
                );
            }
            p.circle_filled(c, 3., ink);
        }
        "invert" => {
            p.circle_stroke(c, 8., stroke);
            p.add(Shape::convex_polygon(
                (0..=16)
                    .map(|i| c + Vec2::angled((i as f32 / 16. - 0.5) * std::f32::consts::PI) * 7.)
                    .collect(),
                ink,
                Stroke::NONE,
            ));
        }
        "more" => {
            for x in [-6., 0., 6.] {
                p.circle_filled(pt(x, 0.), 1.5, ink);
            }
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

pub(crate) fn toggle(
    ui: &mut Ui,
    checked: &mut bool,
    label: impl Into<egui::WidgetText>,
) -> Response {
    let label = label.into();
    if !super::enabled(ui.ctx()) {
        return ui.checkbox(checked, label);
    }
    let caption = label.text().to_owned();
    let width = ui.available_width().max(54.);
    let galley = label.into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        width - 54.,
        egui::TextStyle::Body,
    );
    let (rect, mut r) =
        ui.allocate_exact_size(vec2(width, galley.size().y.max(34.)), egui::Sense::click());
    if r.clicked() {
        *checked = !*checked;
        r.mark_changed();
    }
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            *checked,
            caption.clone(),
        )
    });
    let t = ui.ctx().animate_bool_with_time(
        r.id,
        *checked,
        if super::motion(ui.ctx()) { 0.14 } else { 0. },
    );
    let p = ui.painter();
    let ink = ui.visuals().text_color();
    p.galley(
        rect.left_center() - vec2(0., galley.size().y / 2.),
        galley,
        ink,
    );
    let rail = Rect::from_center_size(rect.right_center() - vec2(21., 0.), vec2(40., 23.));
    p.rect_filled(
        rail,
        12,
        if *checked {
            Color32::from_rgb(42, 139, 124)
        } else {
            ink.gamma_multiply(0.26)
        },
    );
    if r.has_focus() || r.hovered() {
        p.rect_stroke(rail, 12, Stroke::new(1., ink), StrokeKind::Outside);
    }
    p.circle_filled(
        rail.center() + vec2((t - 0.5) * 17., 0.),
        8.5,
        Color32::WHITE,
    );
    r
}

/// Keep the selection visible while the highlight moves between actual laid-out cells.
pub(crate) fn segment<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    current: T,
    choices: &[(T, &str)],
) -> Option<T> {
    segment_icons(ui, id, current, choices, None)
}
pub(crate) fn segment_icons<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    current: T,
    choices: &[(T, &str)],
    glyph: Option<fn(&Ui, egui::Pos2, T)>,
) -> Option<T> {
    let extra = if glyph.is_some() { 24. } else { 0. };
    let bg = ui.painter().add(Shape::Noop);
    let mut clicked = None;
    let origin = ui.next_widget_position();
    let duration = if super::motion(ui.ctx()) { 0.155 } else { 0. };
    let light = super::light(ui.ctx());
    let tint = |a| {
        if light {
            Color32::from_black_alpha(a)
        } else {
            Color32::from_white_alpha(a)
        }
    };
    let mut target = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        let font = egui::TextStyle::Button.resolve(ui.style());
        let desired = choices
            .iter()
            .map(|(_, label)| {
                ui.painter()
                    .layout_no_wrap((*label).into(), font.clone(), Color32::WHITE)
                    .size()
                    .x
                    + 22.
                    + extra
            })
            .collect::<Vec<_>>();
        let spare =
            ((ui.available_width() + 3. - desired.iter().sum::<f32>()) / choices.len() as f32 - 3.)
                .clamp(0., 36.);
        for (&(value, label), width) in choices.iter().zip(desired) {
            let hover = ui.painter().add(Shape::Noop);
            let (rect, r) = ui.allocate_exact_size(vec2(width + spare, 36.), egui::Sense::click());
            let label_rect = ui.painter().text(
                rect.center() + vec2(extra * 0.5, 0.),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                ui.visuals().text_color(),
            );
            if let Some(draw) = glyph {
                draw(ui, label_rect.left_center() - vec2(15., 0.), value);
            }
            let glow = ui.ctx().animate_bool_with_time(
                r.id.with("hover"),
                r.hovered() || r.has_focus(),
                duration,
            );
            if glow > 0. {
                ui.painter().set(
                    hover,
                    Shape::rect_filled(r.rect, 18, tint((glow * 28.) as u8)),
                );
            }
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
        let lerp = |k, v| ui.ctx().animate_value_with_time(id.with(k), v, duration);
        let r = Rect::from_min_size(
            origin
                + vec2(
                    lerp(0, rect.min.x - origin.x),
                    lerp(1, rect.min.y - origin.y),
                ),
            vec2(lerp(2, rect.width()), rect.height()),
        );
        ui.painter().set(bg, Shape::rect_filled(r, 20, tint(39)));
    }
    clicked
}
