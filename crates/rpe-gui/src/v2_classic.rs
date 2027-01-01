//! How the shared controls look in Classic UI. Dialogs and settings are drawn
//! by the same code in both interfaces, so the controls themselves choose the
//! look. A screen cannot show New UI's glass in Classic UI by forgetting to ask.
use egui::collapsing_header::{paint_default_icon, CollapsingState};
use egui::{vec2, Context, CornerRadius, Response, Sense, StrokeKind, TextStyle, Ui, Vec2};
use egui::{WidgetInfo, WidgetText, WidgetType};

/// New UI's corner radius, or the plain window radius in Classic UI.
pub(crate) fn rounding(ctx: &Context, radius: u8) -> CornerRadius {
    if super::enabled(ctx) {
        radius.into()
    } else {
        ctx.global_style().visuals.window_corner_radius
    }
}

/// A named button. Closing and clearing use the cross from egui's title bars.
pub(super) fn icon(ui: &mut Ui, label: &str, glyph: &str) -> Response {
    if glyph != "close" {
        return ui.button(label);
    }
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(18.), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let stroke = ui.style().interact(&r).fg_stroke;
    let cross = rect.shrink(4.);
    let p = ui.painter();
    p.line_segment([cross.left_top(), cross.right_bottom()], stroke);
    p.line_segment([cross.right_top(), cross.left_bottom()], stroke);
    if r.has_focus() {
        p.rect_stroke(rect, 2, (1., stroke.color), StrokeKind::Inside);
    }
    r.on_hover_text(label)
}

/// egui's collapsing header, with room for a control on the same row.
pub(super) fn section(
    ui: &mut Ui,
    title: &str,
    open: bool,
    action: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(("section", title));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, open);
    let header = ui
        .horizontal(|ui| {
            let text = WidgetText::from(title).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                TextStyle::Button,
            );
            let indent = ui.spacing().indent;
            let height = text.size().y.max(ui.spacing().interact_size.y);
            let (rect, r) =
                ui.allocate_exact_size(vec2(indent + text.size().x + 4., height), Sense::click());
            if crate::mouse_click::clicked(&r) {
                state.toggle(ui);
            }
            r.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::CollapsingHeader,
                    ui.is_enabled(),
                    state.is_open(),
                    title,
                )
            });
            let (mut arrow, _) = ui.spacing().icon_rectangles(rect);
            arrow.set_center(egui::pos2(rect.left() + indent / 2., rect.center().y));
            paint_default_icon(
                ui,
                state.openness(ui.ctx()),
                &r.clone().with_new_rect(arrow),
            );
            let color = ui.style().interact(&r).text_color();
            let at = egui::pos2(rect.left() + indent, rect.center().y - text.size().y / 2.);
            ui.painter().galley(at, text, color);
            action(ui);
            r
        })
        .inner;
    state.show_body_indented(&header, ui, body);
}

#[cfg(test)]
#[path = "v2_classic_tests.rs"]
mod tests;
