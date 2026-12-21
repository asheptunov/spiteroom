//! One header in the layout. Only its position changes when the body scrolls.
use egui::{vec2, Align2, Rect, Shape, Stroke, Ui};

pub(crate) fn section(ui: &mut Ui, title: &str, open: bool, body: impl FnOnce(&mut Ui)) {
    section_action(ui, title, open, |_| {}, body)
}
pub(crate) fn section_action(
    ui: &mut Ui,
    title: &str,
    open: bool,
    action: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(("section", title));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), egui::Sense::hover());
    let clip = ui.clip_rect();
    let mut bottom = slot.bottom();
    let shown = state.show_body_unindented(ui, |ui| {
        let mut bounds = ui.clip_rect();
        bounds.min.y = bounds.min.y.max(clip.top() + slot.height());
        ui.set_clip_rect(bounds);
        body(ui);
        bottom = ui.min_rect().bottom();
    });
    // show_body_unindented consumes one child slot until the closing
    // animation finishes. Reserve it while closed so the header action
    // and every subsequent control retain their IDs and keyboard focus.
    if shown.is_none() {
        ui.skip_ahead_auto_ids(1);
    }
    let shift = (clip.top() - slot.top()).clamp(0., (bottom - slot.bottom()).max(0.));
    let rect = slot.translate(vec2(0., shift));
    // Allocate the same child IDs even when the animated panel clips the header.
    let font = egui::FontId::proportional(18.);
    let color = ui.visuals().strong_text_color();
    let galley = ui.painter().layout_no_wrap(title.into(), font, color);
    let start = rect.left() + galley.size().x + 8.;
    let mut action_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("action"))
            .max_rect(Rect::from_min_max(
                egui::pos2(start.min(rect.right()), rect.top()),
                rect.max,
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    action(&mut action_ui);
    let hit = if action_ui.min_rect().width() > 0. {
        rect.with_max_x(start)
    } else {
        rect
    };
    let r = ui.interact(hit, id, egui::Sense::click());
    let caret = rect.right_center() - vec2(14., 0.);
    let arrow_clicked = hit != rect
        && ui
            .interact(
                Rect::from_center_size(caret, vec2(28., 32.)),
                id.with("arrow"),
                egui::Sense::click(),
            )
            .clicked();
    if r.clicked() || arrow_clicked {
        state.toggle(ui);
        state.store(ui.ctx());
    }
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            true,
            state.is_open(),
            title,
        )
    });
    let p = ui.painter_at(rect);
    let ink = if r.hovered() || r.has_focus() {
        ui.visuals().hyperlink_color
    } else {
        color
    };
    p.text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(18.),
        ink,
    );
    let dy = if state.is_open() { 3. } else { -3. };
    p.add(Shape::line(
        vec![
            caret + vec2(-5., -dy),
            caret + vec2(0., dy),
            caret + vec2(5., -dy),
        ],
        Stroke::new(1.6, ink),
    ));
}

// A row can vary by a few points as it moves under the pointer. At the lower
// limit, egui clamps to that frame's height, then scrolls back out on the
// next wheel event. Hold the smaller limit until scrolling away or a real
// content/viewport change. Leave touch momentum and explicit jumps alone.
pub(crate) fn settle_scroll<T>(
    ctx: &egui::Context,
    mut out: egui::scroll_area::ScrollAreaOutput<T>,
) {
    let id = out.id.with("hard stop");
    let limit = (out.content_size.y - out.inner_rect.height()).max(0.);
    let at = out.state.offset.y;
    let wheel = ctx.input(|i| i.smooth_scroll_delta().y);
    let previous = ctx.data_mut(|d| d.remove_temp::<f32>(id));
    if wheel > 0. || out.state.velocity().y != 0. || limit <= 0. {
        return;
    }
    let held = previous.filter(|old| (*old - limit).abs() <= 4. && (at - *old).abs() <= 4.);
    if at >= limit || held.is_some() {
        let stop = held.unwrap_or(limit).min(limit);
        ctx.data_mut(|d| d.insert_temp(id, stop));
        if at > stop {
            out.state.offset.y = stop;
            out.state.store(ctx, out.id);
        }
    }
}
