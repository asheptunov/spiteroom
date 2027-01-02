//! Shared geometry keeps icons independent of the installed symbol fonts.
use egui::{vec2, Color32, Rect, Response, Shape, Stroke, StrokeKind, Ui, Vec2};

#[path = "v2_control_symbols.rs"]
mod symbols;

pub(crate) fn icon(ui: &mut Ui, label: &str, glyph: &str) -> Response {
    if !super::enabled(ui.ctx()) {
        return super::classic::icon(ui, label, glyph);
    }
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    let p = ui.painter();
    let lit = ui
        .ctx()
        .animate_bool_with_time(r.id, r.hovered() || r.has_focus(), 0.11);
    let c = rect.center();
    let active = r.is_pointer_button_down_on() || glyph == "unpin";
    let ink = if matches!(glyph, "trash" | "remove") {
        Color32::from_rgb(255, 126, 124)
    } else if super::light(ui.ctx()) {
        Color32::from_gray(35)
    } else {
        Color32::from_gray(246)
    };
    let radius = 16.
        + if super::motion(ui.ctx()) {
            1.8 * lit
        } else {
            0.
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
        let path = points.iter().map(|&(x, y)| pt(x, y)).collect();
        p.add(Shape::line(path, stroke));
    };
    match glyph {
        "settings" => symbols::settings(p, c, scale, stroke),
        "info" => {
            p.circle_filled(pt(0., -5.), 1.45 * scale, ink);
            line(&[(-2., -1.), (0., -1.), (0., 6.)]);
            line(&[(-2., 6.), (2., 6.)]);
        }
        "rows" | "columns" => {
            let t = ui.ctx().animate_bool_with_time(
                r.id.with("orientation"),
                glyph == "rows",
                if super::motion(ui.ctx()) { 0.18 } else { 0. },
            );
            let rot = egui::emath::Rot2::from_angle(t * std::f32::consts::FRAC_PI_2);
            let point = |x, y| c + rot * vec2(x, y) * scale;
            for sign in [-1., 1.] {
                let (a, b) = (sign * 3., sign * 9.);
                p.add(Shape::closed_line(
                    vec![point(a, -7.), point(b, -7.), point(b, 7.), point(a, 7.)],
                    Stroke::new(1.35, ink),
                ));
            }
            for y in [-7., -3., 1., 5.] {
                p.line_segment([point(0., y), point(0., y + 2.)], Stroke::new(1.2, ink));
            }
        }
        "copy" => {
            line(&[
                (-5., 2.),
                (-7., 2.),
                (-7., -6.),
                (-6., -7.),
                (2., -7.),
                (2., -5.),
            ]);
            p.rect_stroke(
                Rect::from_center_size(pt(2., 2.), Vec2::splat(10. * scale)),
                2,
                stroke,
                StrokeKind::Middle,
            );
        }
        "download" => {
            line(&[(0., -8.), (0., 3.)]);
            line(&[(-5., -2.), (0., 3.), (5., -2.)]);
            line(&[(-7., 7.), (7., 7.)]);
        }
        "empty-dropper" => {}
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
        "minus" => line(&[(-7., 0.), (7., 0.)]),
        "plus" => {
            line(&[(-7., 0.), (7., 0.)]);
            line(&[(0., -7.), (0., 7.)]);
        }
        "close" | "remove" => {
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
        "save" => {
            line(&[
                (-7., -7.),
                (4., -7.),
                (7., -4.),
                (7., 7.),
                (-7., 7.),
                (-7., -7.),
            ]);
            line(&[(-4., -7.), (-4., -2.), (3., -2.), (3., -7.)]);
            line(&[(-4., 7.), (-4., 2.), (4., 2.), (4., 7.)]);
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
        let response = ui.checkbox(checked, label.clone());
        return crate::mouse_click::recover_checkbox(response, checked, label.text());
    }
    let caption = label.text().to_owned();
    draw_switch(ui, checked, label, &caption, true, false)
}

/// Compact trailing switch for a row that already draws a label or heading.
pub(crate) fn switch(ui: &mut Ui, checked: &mut bool, caption: &str) -> Response {
    if !super::enabled(ui.ctx()) {
        let response = ui.checkbox(checked, "");
        let r = crate::mouse_click::recover_checkbox(response, checked, caption);
        let on = *checked;
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, caption)
        });
        return r;
    }
    draw_switch(ui, checked, "".into(), caption, false, false)
}

pub(super) fn draw_switch(
    ui: &mut Ui,
    checked: &mut bool,
    label: egui::WidgetText,
    caption: &str,
    full: bool,
    preview: bool,
) -> Response {
    let width = if full {
        ui.available_width().max(54.)
    } else {
        44.
    };
    let extra = if preview {
        super::preview::width(ui) + 6.
    } else {
        0.
    };
    let galley = label.into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        (width - 54. - extra).max(1.),
        egui::TextStyle::Body,
    );
    let (rect, mut r) =
        ui.allocate_exact_size(vec2(width, galley.size().y.max(34.)), egui::Sense::click());
    if crate::mouse_click::clicked(&r) {
        *checked = !*checked;
        r.mark_changed();
    }
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            *checked,
            caption,
        )
    });
    let t = ui.ctx().animate_bool_with_time(
        r.id,
        *checked,
        if super::motion(ui.ctx()) { 0.14 } else { 0. },
    );
    let p = ui.painter();
    let ink = ui.visuals().text_color();
    if preview {
        super::preview::paint(ui, rect.left_center() + vec2(galley.size().x + 6., 0.), &r);
    }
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

// Import is the exception to the switch convention. A check marks what
// will be included in this batch, including the choices on each thumbnail.
pub(crate) fn import_check(
    ui: &mut Ui,
    checked: &mut bool,
    label: impl Into<egui::WidgetText>,
) -> Response {
    import_branch(ui, checked, label, false)
}

pub(crate) fn import_branch(
    ui: &mut Ui,
    checked: &mut bool,
    label: impl Into<egui::WidgetText>,
    mixed: bool,
) -> Response {
    ui.add(egui::Checkbox::new(checked, label).indeterminate(mixed))
}

/// An idle unselected egui button omits the frame stroke from its allocation.
/// A justified popup remembers its widest row, so a stroke on hover would
/// feed two more points back into every subsequent layout.
pub(crate) fn dropdown(salt: impl std::hash::Hash) -> egui::ComboBox {
    style_dropdown(egui::ComboBox::from_id_salt(salt))
}
pub(crate) fn labeled_dropdown(label: &str) -> egui::ComboBox {
    style_dropdown(egui::ComboBox::from_label(label))
}
fn style_dropdown(combo: egui::ComboBox) -> egui::ComboBox {
    combo.popup_style(
        (|s: &mut egui::Style| {
            let w = &mut s.visuals.widgets;
            for state in [&mut w.inactive, &mut w.active, &mut w.open, &mut w.hovered] {
                state.bg_stroke = egui::Stroke::NONE;
            }
        })
        .into(),
    )
}
