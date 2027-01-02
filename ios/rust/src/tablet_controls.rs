use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, WidgetType,
};

use super::{glass, Knob, CONTROL, INK, RIM, SECONDARY};
use std::ops::RangeInclusive;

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

/// Standard close control for glass dialogs, with a full-size touch target.
pub(in crate::app) fn dialog_close(ui: &mut Ui, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(CONTROL, CONTROL), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "Close"));
        let visuals = ui.style().interact(&response);
        let ink = visuals.fg_stroke.color;
        let rim = if response.has_focus() {
            Stroke::new(2.0, ink)
        } else {
            visuals.bg_stroke
        };
        let center = rect.center();
        let painter = ui.painter();
        painter.circle(center, CONTROL / 2.0 - 2.0, visuals.bg_fill, rim);
        for direction in [1.0, -1.0] {
            let arm = vec2(6.0, 6.0 * direction);
            painter.line_segment([center - arm, center + arm], Stroke::new(1.75, ink));
        }
        if response.has_focus() {
            response.show_tooltip_text("Close");
        }
        response
            .on_hover_text("Close")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    })
    .inner
}

pub(super) fn adjustment(
    ui: &mut Ui,
    row: Rect,
    kind: Knob,
    value: &mut f32,
    active: Option<Knob>,
    fine: bool,
) -> bool {
    let format = match kind {
        Knob::Exposure => ValueFormat::Exposure,
        Knob::Temperature => ValueFormat::Kelvin,
        Knob::SharpenRadius => ValueFormat::Radius,
        kind if *kind.range().start() >= 0.0 => ValueFormat::Unsigned,
        _ => ValueFormat::Relative,
    };
    draw_adjustment(
        ui,
        row,
        value,
        SliderSpec {
            title: kind.label(),
            range: kind.range(),
            format,
            description: kind.description(),
            center_tick: *kind.range().start() < 0.0,
        },
        active.is_some_and(|active| active != kind),
        fine,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueFormat {
    Exposure,
    Kelvin,
    Relative,
    Radius,
    Unsigned,
    Percent,
}

struct SliderSpec {
    title: &'static str,
    range: RangeInclusive<f32>,
    format: ValueFormat,
    description: &'static str,
    center_tick: bool,
}

pub(in crate::app) fn local_adjustment(
    ui: &mut Ui,
    row: Rect,
    title: &'static str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    description: &'static str,
    fine: bool,
) -> bool {
    let center_tick = *range.start() < 0.0;
    let format = match title {
        "Exposure" => ValueFormat::Exposure,
        "Size" | "Feather" | "Flow" | "Density" | "Low" | "High" => ValueFormat::Percent,
        _ => ValueFormat::Relative,
    };
    draw_adjustment(
        ui,
        row,
        value,
        SliderSpec {
            title,
            range,
            format,
            description,
            center_tick,
        },
        false,
        fine,
    )
}

fn draw_adjustment(
    ui: &mut Ui,
    row: Rect,
    value: &mut f32,
    spec: SliderSpec,
    dimmed: bool,
    fine: bool,
) -> bool {
    let SliderSpec {
        title,
        range,
        format,
        description,
        center_tick,
    } = spec;
    let (decimals, speed, step) = match format {
        ValueFormat::Exposure => (2, 0.01, 0.01),
        ValueFormat::Kelvin => (0, 10.0, 10.0),
        ValueFormat::Radius => (1, 0.01, 0.1),
        ValueFormat::Relative | ValueFormat::Unsigned | ValueFormat::Percent => (0, 0.3, 1.0),
    };
    // Display rounding is not an edit. In particular, merely opening Color
    // while as-shot is selected must preserve the camera's exact estimate.
    let factor = 10_f32.powi(decimals as i32);
    let mut display = ((*value * factor).round() / factor).clamp(*range.start(), *range.end());
    let original = display;
    let mut child = ui.new_child(UiBuilder::new().id_salt(title).max_rect(row));
    if dimmed {
        child.set_opacity(0.48);
    }
    let value_width = if matches!(format, ValueFormat::Exposure | ValueFormat::Kelvin) {
        80.0
    } else {
        54.0
    };
    let field = Rect::from_min_size(
        pos2(row.right() - value_width, row.top()),
        vec2(value_width, CONTROL),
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
    if !fine && center_tick {
        child.painter().line_segment(
            [tick - vec2(0.0, 5.0), tick + vec2(0.0, 5.0)],
            Stroke::new(1.0, SECONDARY.gamma_multiply(0.55)),
        );
    }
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
    let control = if fine {
        let mut active = false;
        slider.horizontal(|ui| {
            for (glyph, direction, accessible) in [("−", -1.0, "Decrease"), ("+", 1.0, "Increase")]
            {
                let response = ui.add_sized(
                    [(rail.width() - ui.spacing().item_spacing.x) / 2.0, CONTROL],
                    egui::Button::new(glyph),
                );
                response.widget_info(|| {
                    WidgetInfo::labeled(
                        WidgetType::Button,
                        ui.is_enabled(),
                        format!("{accessible} {title}"),
                    )
                });
                if response.clicked() {
                    display = (display + direction * step).clamp(*range.start(), *range.end());
                }
                active |= response.is_pointer_button_down_on();
            }
        });
        active
    } else {
        let response = slider.add(
            egui::Slider::new(&mut display, range.clone())
                .show_value(false)
                .fixed_decimals(decimals)
                .logarithmic(format == ValueFormat::Kelvin || title == "Size")
                .trailing_fill(false),
        );
        response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), display as f64, title));
        response
            .on_hover_text(description)
            .is_pointer_button_down_on()
    };
    let mut numeric = child.new_child(UiBuilder::new().id_salt("value").max_rect(field));
    numeric.spacing_mut().interact_size.y = field.height();
    let number = egui::DragValue::new(&mut display)
        .range(range)
        .speed(speed)
        .fixed_decimals(decimals)
        .custom_formatter(move |value, _| {
            if format == ValueFormat::Exposure {
                format!("{value:+.2} EV")
            } else if format == ValueFormat::Kelvin {
                format!("{value:.0}")
            } else if format == ValueFormat::Radius {
                format!("{value:.1}")
            } else if format == ValueFormat::Unsigned {
                format!("{value:.0}")
            } else if format == ValueFormat::Percent {
                format!("{value:.0}%")
            } else {
                format!("{value:+.0}")
            }
        })
        .custom_parser(|text| {
            text.trim()
                .trim_end_matches("EV")
                .trim_end_matches('%')
                .trim()
                .parse()
                .ok()
        });
    let numeric = numeric.add_sized(field.size(), number);
    if original != display {
        *value = display;
    }
    let help = format!("{} Tap the number to enter a value.", description);
    let numeric = numeric.on_hover_text(help);
    control || numeric.is_pointer_button_down_on() || numeric.has_focus()
}

#[test]
fn displaying_a_fractional_as_shot_value_does_not_edit_it() {
    let ctx = egui::Context::default();
    let mut temperature = 5489.25;
    let mut tint = 7.63;
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        egui::CentralPanel::default().show_inside(ui, |ui| {
            let row = Rect::from_min_size(ui.min_rect().min, vec2(250.0, 88.0));
            adjustment(ui, row, Knob::Temperature, &mut temperature, None, false);
            adjustment(
                ui,
                row.translate(vec2(0.0, 88.0)),
                Knob::Tint,
                &mut tint,
                None,
                false,
            );
        });
    });
    assert_eq!(temperature, 5489.25);
    assert_eq!(tint, 7.63);
}
