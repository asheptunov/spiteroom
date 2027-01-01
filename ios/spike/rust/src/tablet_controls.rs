use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, WidgetType,
};

use super::{glass, Knob, CONTROL, INK, RIM, SECONDARY};

pub(super) fn glass_button(
    ui: &Ui,
    rect: Rect,
    label: &str,
    accessible: &str,
    selected: bool,
    lens: bool,
) -> bool {
    let response = ui.interact(rect, ui.id().with(accessible), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, accessible)
    });
    let painter = ui.painter();
    let rim = if response.has_focus() {
        Color32::from_gray(225)
    } else if response.hovered() {
        Color32::from_white_alpha(100)
    } else {
        RIM
    };
    let alpha = if response.is_pointer_button_down_on() {
        54
    } else if selected {
        37
    } else if response.hovered() {
        23
    } else {
        0
    };
    if lens {
        glass(painter, rect, 22);
    }
    if alpha != 0 || response.has_focus() {
        painter.rect(
            rect.shrink(3.0),
            20,
            Color32::from_white_alpha(alpha),
            Stroke::new(1.0, rim),
            StrokeKind::Inside,
        );
    }
    let ink = if ui.is_enabled() {
        INK
    } else {
        SECONDARY.gamma_multiply(0.55)
    };
    let mut center = rect.center();
    if lens {
        let at = center - vec2(if label.is_empty() { 0.0 } else { 32.0 }, 0.0);
        for (row, knob) in [(-5.0, -3.0), (0.0, 3.0), (5.0, -1.0)] {
            painter.line_segment(
                [at + vec2(-7.0, row), at + vec2(7.0, row)],
                Stroke::new(1.0, ink),
            );
            painter.circle_filled(at + vec2(knob, row), 1.7, ink);
        }
        center.x += 9.0;
    }
    if !label.is_empty() {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(15.0),
            ink,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub(super) fn adjustment(
    ui: &mut Ui,
    row: Rect,
    kind: Knob,
    value: &mut f32,
    active: Option<Knob>,
) -> bool {
    let (title, range, decimals, speed) = match kind {
        Knob::Exposure => ("Exposure", -3.0..=3.0, 2, 0.05),
        Knob::Contrast => ("Contrast", -100.0..=100.0, 0, 1.0),
    };
    let mut child = ui.new_child(UiBuilder::new().id_salt(title).max_rect(row));
    if active.is_some_and(|active| active != kind) {
        child.set_opacity(0.48);
    }
    let value_width = if kind == Knob::Exposure { 71.0 } else { 54.0 };
    let field = Rect::from_min_size(
        pos2(row.right() - value_width, row.top()),
        vec2(value_width, 32.0),
    );
    let rail = Rect::from_min_size(pos2(row.left(), field.bottom()), vec2(row.width(), CONTROL));
    child.painter().text(
        pos2(row.left() + 1.0, field.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(15.0),
        INK,
    );
    let tick = rail.center();
    child.painter().line_segment(
        [tick - vec2(0.0, 5.0), tick + vec2(0.0, 5.0)],
        Stroke::new(1.0, SECONDARY.gamma_multiply(0.55)),
    );
    let mut slider = child.new_child(UiBuilder::new().id_salt("rail").max_rect(rail));
    slider.spacing_mut().slider_width = rail.width();
    let widgets = &mut slider.visuals_mut().widgets;
    for (widget, fill) in [
        (&mut widgets.inactive, 64),
        (&mut widgets.hovered, 80),
        (&mut widgets.active, 96),
    ] {
        widget.bg_fill = Color32::from_gray(fill);
        widget.fg_stroke = Stroke::new(1.0, Color32::from_white_alpha(174));
    }
    let control = slider.add(
        egui::Slider::new(value, range.clone())
            .show_value(false)
            .fixed_decimals(decimals)
            .trailing_fill(false),
    );
    control.widget_info(|| WidgetInfo::slider(ui.is_enabled(), *value as f64, title));
    let mut numeric = child.new_child(UiBuilder::new().id_salt("value").max_rect(field));
    numeric.spacing_mut().interact_size.y = field.height();
    let number = egui::DragValue::new(value)
        .range(range)
        .speed(speed)
        .fixed_decimals(decimals)
        .custom_formatter(move |value, _| {
            if kind == Knob::Exposure {
                format!("{value:+.2} EV")
            } else {
                format!("{value:+.0}")
            }
        })
        .custom_parser(|text| text.trim().trim_end_matches("EV").trim().parse().ok());
    let numeric = numeric.add_sized(field.size(), number);
    control.dragged() || numeric.dragged()
}
