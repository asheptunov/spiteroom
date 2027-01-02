//! Shared segmented controls and channel-aware ink.
use egui::{vec2, Color32, Id, Rect, Shape, Stroke, StrokeKind, Ui};
use rpe_core::RangeChannel;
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
    draw(ui, id, current, choices, glyph, |_, _| None, None, None)
}

pub(crate) fn segment_preview<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    current: T,
    choices: &[(T, &str)],
    value: T,
    feature: super::preview::Feature,
    hint: &str,
) -> Option<T> {
    draw(
        ui,
        id,
        current,
        choices,
        None,
        |_, _| None,
        Some((value, feature, hint)),
        None,
    )
}

pub(crate) fn channels(
    ui: &mut Ui,
    id: Id,
    current: RangeChannel,
    choices: &[(RangeChannel, &str)],
) -> Option<RangeChannel> {
    draw(ui, id, current, choices, None, channel_ink, None, None)
}

pub(crate) fn explained<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    current: T,
    choices: &[(T, &str)],
    explain: impl Fn(T) -> (&'static str, bool),
) -> Option<T> {
    draw(
        ui,
        id,
        current,
        choices,
        None,
        |_, _| None,
        None,
        Some(&explain),
    )
}

#[allow(clippy::too_many_arguments)]
fn draw<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    current: T,
    choices: &[(T, &str)],
    glyph: Option<fn(&Ui, egui::Pos2, T)>,
    ink: fn(T, bool) -> Option<Color32>,
    feature: Option<(T, super::preview::Feature, &str)>,
    explain: Option<&dyn Fn(T) -> (&'static str, bool)>,
) -> Option<T> {
    let badge_width = feature
        .filter(|(_, stage, _)| stage.preview())
        .map(|(value, _, _)| (value, super::preview::width(ui) + 5.));
    let badge = |v: T| {
        badge_width
            .filter(|(value, _)| *value == v)
            .map_or(0., |(_, w)| w)
    };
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
            .map(|(value, label)| {
                ui.painter()
                    .layout_no_wrap((*label).into(), font.clone(), Color32::WHITE)
                    .size()
                    .x
                    + 22.
                    + extra
                    + badge(*value)
            })
            .collect::<Vec<_>>();
        // Leave room for egui's pixel rounding. Reduce the inset down to
        // 6 points per side before wrapping a final option onto a new row.
        let spare = ((ui.available_width() + 3. - desired.iter().sum::<f32>())
            / choices.len() as f32
            - 3.5)
            .clamp(-10., 36.);
        for (&(value, label), width) in choices.iter().zip(desired) {
            let hover = ui.painter().add(Shape::Noop);
            let help = explain.map(|hint| hint(value));
            let enabled = help.is_none_or(|(_, enabled)| enabled);
            let size = vec2(width + spare, 36.);
            let (rect, r) = if enabled {
                ui.allocate_exact_size(size, egui::Sense::click())
            } else {
                ui.add_enabled_ui(false, |ui| {
                    ui.allocate_exact_size(size, egui::Sense::click())
                })
                .inner
            };
            let label_rect = ui.painter().text(
                rect.center() + vec2((extra - badge(value)) * 0.5, 0.),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                if enabled {
                    ink(value, light).unwrap_or_else(|| ui.visuals().text_color())
                } else {
                    ui.visuals().weak_text_color()
                },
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
                    enabled && ui.is_enabled(),
                    value == current,
                    label,
                )
            });
            if let Some((hint, _)) = help {
                super::help(r.clone(), hint);
            }
            if badge(value) > 0. {
                super::preview::paint(ui, label_rect.right_center() + vec2(5., 0.), &r);
            }
            if let Some((_, _, hint)) = feature {
                super::help(r.clone(), hint);
            }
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
            if enabled && crate::mouse_click::clicked(&r) {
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

fn channel_ink(label: RangeChannel, light: bool) -> Option<Color32> {
    let [r, g, b] = match (label, light) {
        (RangeChannel::Red, false) => [255, 159, 157],
        (RangeChannel::Green, false) => [132, 232, 158],
        (RangeChannel::Blue, false) => [151, 201, 255],
        (RangeChannel::Red, true) => [143, 20, 27],
        (RangeChannel::Green, true) => [0, 93, 42],
        (RangeChannel::Blue, true) => [12, 61, 143],
        _ => return None,
    };
    Some(Color32::from_rgb(r, g, b))
}
