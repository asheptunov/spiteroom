//! Full-window surfaces for Import and Settings. Separate areas keep
//! returning to the workspace independent of the current document and zoom.
use super::*;
use egui::{vec2, Color32, Id, Rect, Ui, UiBuilder};

pub(crate) fn page(ctx: &egui::Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    page_with_action(ctx, title, |_| {}, body)
}

pub(crate) fn page_with_action(
    ctx: &egui::Context,
    title: &str,
    action: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) -> bool {
    let bounds = ctx.content_rect();
    let mut back = false;
    let popup = egui::Popup::is_any_open(ctx);
    let shown = egui::Area::new(Id::new(("gallery page", title == "Settings")))
        .order(egui::Order::Middle)
        .fixed_pos(bounds.min)
        .constrain(false)
        .fade_in(false)
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            ui.set_min_size(bounds.size());
            ui.set_max_size(bounds.size());
            let light = v2::light(ctx);
            let bg = if light {
                Color32::from_rgb(230, 230, 228)
            } else {
                Color32::from_rgb(33, 33, 35)
            };
            ui.painter().rect_filled(bounds, 0, bg);
            {
                let t = if v2::motion(ctx) {
                    ctx.animate_bool_with_time(Id::new("settings veil"), true, 0.2)
                } else {
                    1.
                };
                if let Some(shape) = crate::v2_glass::frost::backdrop(ctx, bounds, 0, 1. - 0.87 * t)
                {
                    ui.painter().add(shape);
                }
                ui.set_opacity(t);
            }
            let left = bounds.left_top() + vec2(24., 21.);
            let mut nav = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(left + vec2(10., 3.), vec2(32., 32.))),
            );
            back = crate::mouse_click::clicked(&v2::icon(&mut nav, "Back", "prev"));
            let mut row = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(left, vec2(bounds.width() - 48., 38.)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let action_bounds = Rect::from_min_max(
                egui::pos2((bounds.right() - 110.).max(left.x), left.y),
                bounds.right_top() + vec2(-24., 59.),
            );
            let mut actions = ui.new_child(
                UiBuilder::new()
                    .max_rect(action_bounds)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            action(&mut actions);
            row.add_space(86.);
            row.label(egui::RichText::new(title).heading().strong());
            let mut content = bounds.shrink2(vec2(24., 14.));
            content.min.y = left.y + 52.;
            let mut page = ui.new_child(UiBuilder::new().max_rect(content));
            body(&mut page);
        });
    // Settings is modal over toasts and notices. Import has lenses of its own.
    if title == "Settings" {
        crate::v2_focus::hold(&Some(shown));
    }
    // Escape belongs to the innermost dialog, then the current page.
    let mouse_back = ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1));
    back || (!popup
        && !ctx.any_popup_open()
        && !crate::v2_focus::foreign_modal(ctx)
        && (mouse_back
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))))
}
