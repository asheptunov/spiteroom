//! One header in the layout. Only its position changes when the body scrolls.
use egui::{vec2, Align2, Rect, Shape, Stroke, Ui};

/// Space between the last control of an open section and the next divider.
const END: f32 = 8.;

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
    if !super::enabled(ui.ctx()) {
        return super::classic::section(ui, title, open, action, body);
    }
    // Draw only between peers. A closing body reports its full unanimated
    // bounds, whereas the next header always occupies its actual layout slot.
    let pass = ui.ctx().cumulative_pass_nr();
    let peer = ui.unique_id().with("section boundary");
    let follows = ui.data_mut(|d| {
        let same = d.get_temp::<u64>(peer) == Some(pass);
        d.insert_temp(peer, pass);
        same
    });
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
        // Tall controls at the end would otherwise touch the next divider.
        ui.add_space(END);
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
    // Use the bundled heading face, even when body copy happens to be 18pt.
    let mut font = egui::TextStyle::Heading.resolve(ui.style());
    font.size = 18.;
    let color = ui.visuals().strong_text_color();
    let galley = ui
        .painter()
        .layout_no_wrap(title.into(), font.clone(), color);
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
    if follows {
        ui.painter().hline(
            slot.x_range(),
            slot.top() - ui.spacing().item_spacing.y * 0.5,
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    }
    let p = ui.painter_at(rect);
    let ink = if r.hovered() || r.has_focus() {
        ui.visuals().hyperlink_color
    } else {
        color
    };
    p.text(rect.left_center(), Align2::LEFT_CENTER, title, font, ink);
    draw_caret(&p, id, caret, state.is_open(), ink);
}

fn caret_turn(ctx: &egui::Context, id: egui::Id, open: bool) -> f32 {
    let duration = if super::enabled(ctx) && super::motion(ctx) && !super::instant(ctx) {
        ctx.global_style().animation_time
    } else {
        0.
    };
    let turn = ctx.animate_bool_with_time(id.with("caret rotation"), open, duration);
    std::f32::consts::PI * turn
}

pub(crate) fn draw_caret(
    p: &egui::Painter,
    id: egui::Id,
    caret: egui::Pos2,
    open: bool,
    ink: egui::Color32,
) {
    let rotation = egui::emath::Rot2::from_angle(caret_turn(p.ctx(), id, open));
    let points = [vec2(-5., 3.), vec2(0., -3.), vec2(5., 3.)].map(|point| caret + rotation * point);
    p.add(Shape::line(points.to_vec(), Stroke::new(1.6, ink)));
}

#[test]
fn caret_rotation_animates_only_in_new_ui_with_motion_enabled() {
    use std::f32::consts::PI;

    for (gallery, low_motion, instant) in [
        (true, false, false),
        (true, true, false),
        (true, false, true),
        (false, false, false),
    ] {
        let ctx = egui::Context::default();
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new("gallery"), gallery);
            d.insert_temp(egui::Id::new("low motion"), low_motion);
            d.insert_temp(egui::Id::new("quick collapse"), instant);
        });
        let mut turn = 0.;
        let mut frame = |time, open| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| turn = caret_turn(ui.ctx(), egui::Id::new("test caret"), open),
            );
            turn
        };
        assert_eq!(frame(0., false), 0.);
        let opening = frame(0.02, true);
        if gallery && !low_motion && !instant {
            assert!(opening > 0. && opening < PI);
            let closing = frame(0.03, false);
            assert!(closing > 0. && closing < opening);
        } else {
            assert_eq!(opening, PI);
        }
    }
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

/// One explanation for keyboard focus, hover and a disabled control.
pub(crate) fn help(response: egui::Response, text: &str) -> egui::Response {
    if response.has_focus() {
        super::help_marker::focus_hint(&response, text);
        response
    } else {
        response.on_hover_text(text).on_disabled_hover_text(text)
    }
}

/// A short comment on the interface. Every such string uses this one style, so
/// it never competes with labels and values. Prefer a tooltip or no string.
/// Warnings, errors and questions that ask for consent are not notes.
pub(crate) fn note(ui: &mut Ui, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text).small().weak()).wrap())
}

/// Reserve the leading label and anchor a control or a read-only value to the
/// trailing edge. Long values can truncate without changing the panel width.
pub(crate) fn setting_row<T>(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    control: impl FnOnce(&mut Ui) -> T,
) -> T {
    ui.horizontal(|ui| {
        ui.label(label).on_hover_text(hint);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control)
            .inner
    })
    .inner
}

#[test]
fn an_open_section_leaves_room_above_the_next_divider() {
    let ctx = egui::Context::default();
    super::enable(&ctx, true);
    let mut last = 0.;
    let mut out = None;
    for _ in 0..2 {
        out = Some(ctx.run_ui(Default::default(), |ui| {
            ui.set_width(300.);
            section(ui, "First", true, |ui| {
                last = ui.button("Last control").rect.bottom();
            });
            section(ui, "Next", false, |_| {});
        }));
    }
    let line = out
        .unwrap()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::LineSegment { points, .. } if points[1].x - points[0].x > 290. => {
                Some(points[0].y)
            }
            _ => None,
        })
        .expect("a divider");
    assert!(line - last >= END, "{} above the divider", line - last);
}

#[test]
fn only_peer_sections_get_a_divider() {
    let ctx = egui::Context::default();
    super::enable(&ctx, true);
    for _ in 0..2 {
        let out = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(300.);
            section(ui, "First", true, |ui| {
                ui.label("One");
            });
            section(ui, "Last", false, |ui| {
                ui.label("Two");
            });
        });
        let lines = out
            .shapes
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, Shape::LineSegment { points, .. }
                if points[1].x - points[0].x > 290.)
            })
            .count();
        assert_eq!(lines, 1);
    }
}
