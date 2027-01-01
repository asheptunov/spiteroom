//! Keyboard focus shared by every surface (#601): which surfaces are no Tab
//! stop, which windows are modal, and the ring drawn around the focused control.
use egui::{
    Context, CornerRadius, Event, Id, InnerResponse, InputState, Key, LayerId, Rect, Shape, Stroke,
    StrokeKind,
};

/// For lens, popup and handle backgrounds. They block clicks from passing
/// through without becoming an invisible Tab stop.
pub(crate) const SURFACE: egui::Sense = egui::Sense::CLICK;

/// Whether this frame's input came from a keyboard or a screen reader.
pub(crate) fn typed(i: &InputState) -> bool {
    !i.keys_down.is_empty()
        || i.events.iter().any(|e| {
            matches!(
                e,
                Event::Key { pressed: true, .. }
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Ime(_)
                    | Event::AccessKitActionRequest(_)
            )
        })
}

fn held(layer: LayerId) -> Id {
    Id::new(("modal window", layer))
}

/// Make a window modal: controls behind it take no focus or clicks, and
/// `input_owner` keeps every shortcut from reaching them. Of several windows
/// held in one frame, the last one shown is on top.
pub(crate) fn hold<R>(window: &Option<InnerResponse<R>>) {
    let Some(window) = window else { return };
    let (ctx, layer) = (&window.response.ctx, window.response.layer_id);
    ctx.memory_mut(|m| m.set_modal_layer(layer));
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(held(layer), pass));
}

fn held_at(ctx: &Context, layer: LayerId) -> Option<u64> {
    ctx.data(|d| d.get_temp(held(layer)))
}

/// An `egui::Modal` is on top, which takes its own Escape.
pub(crate) fn foreign_modal(ctx: &Context) -> bool {
    ctx.memory(|m| m.top_modal_layer())
        .is_some_and(|layer| held_at(ctx, layer).is_none())
}

#[derive(Clone, Copy, Default)]
struct Last {
    keyboard: bool,
    /// The focused control of a held window, to survive an arrow key that
    /// egui aims at a control behind it.
    in_modal: Option<Id>,
    arrow: u64,
}

/// End of a frame.
pub(crate) fn finish_frame(ctx: &Context) {
    let key = Id::new("focus ring");
    let mut last: Last = ctx.data(|d| d.get_temp(key)).unwrap_or_default();
    let pass = ctx.cumulative_pass_nr();
    let (typed, pointed, arrow) = ctx.input(|i| {
        let arrows = [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ];
        (
            typed(i),
            i.pointer.any_pressed(),
            arrows.iter().any(|&k| i.key_pressed(k)),
        )
    });
    // The ring follows the keyboard. A click puts it away.
    last.keyboard = (last.keyboard || typed) && !pointed;
    if arrow {
        last.arrow = pass;
    }
    let focused = ctx.memory(|m| m.focused());
    match ctx.memory(|m| m.top_modal_layer()) {
        Some(layer) if held_at(ctx, layer).is_some() => {
            if held_at(ctx, layer) != Some(pass) {
                // The window just closed. One more frame hands focus back.
                ctx.request_repaint();
                last.in_modal = None;
            } else if focused.is_some() {
                last.in_modal = focused;
            } else if let Some(id) = last.in_modal.filter(|_| pass <= last.arrow + 2) {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        _ => last.in_modal = None,
    }
    ctx.data_mut(|d| d.insert_temp(key, last));
    if last.keyboard && crate::v2::enabled(ctx) {
        ring(ctx);
    }
}

/// The focused tile of a photo grid outlines the keyboard position itself.
pub(crate) fn outlined(ctx: &Context, id: Id) {
    ctx.data_mut(|d| d.insert_temp(Id::new("own outline"), id));
}

#[derive(Clone, Copy)]
struct Target {
    pass: u64,
    layer_id: LayerId,
    rect: Rect,
    clip_rect: Rect,
    corner_radius: CornerRadius,
}

/// Outline a composite control's outer frame when `id` has keyboard focus.
pub(crate) fn target(
    ctx: &Context,
    id: Id,
    layer_id: LayerId,
    rect: Rect,
    clip_rect: Rect,
    corner_radius: impl Into<CornerRadius>,
) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new(("focus target", id)),
            Target {
                pass,
                layer_id,
                rect,
                clip_rect,
                corner_radius: corner_radius.into(),
            },
        );
    });
}

const RING_EXPAND: f32 = 2.;

/// One ring for every other control, painted or standard.
pub(crate) fn ring_color(ctx: &Context) -> egui::Color32 {
    if crate::v2::light(ctx) {
        egui::Color32::from_rgb(0, 90, 200)
    } else {
        egui::Color32::from_rgb(130, 190, 255)
    }
}

fn ring(ctx: &Context) {
    let Some(id) = ctx
        .memory(|m| m.focused())
        .filter(|&id| ctx.data(|d| d.get_temp(Id::new("own outline"))) != Some(id))
    else {
        return;
    };
    let pass = ctx.cumulative_pass_nr();
    let registered = ctx
        .data(|d| d.get_temp::<Target>(Id::new(("focus target", id))))
        .filter(|t| t.pass == pass);
    let (layer_id, rect, clip_rect, radius) = if let Some(target) = registered {
        (
            target.layer_id,
            target.rect,
            target.clip_rect,
            concentric_radius(target.corner_radius, target.rect, RING_EXPAND),
        )
    } else {
        let Some(r) = ctx.read_response(id) else {
            return;
        };
        let radius = painted_corner_radius(ctx, r.layer_id, r.rect)
            .map(|inner| concentric_radius(inner, r.rect, RING_EXPAND))
            .unwrap_or_else(|| fallback_radius(r.rect));
        (r.layer_id, r.rect, r.interact_rect, radius)
    };
    if !clip_rect.is_positive() {
        return;
    }
    ctx.layer_painter(layer_id)
        .with_clip_rect(clip_rect.expand(4.))
        .rect_stroke(
            rect.expand(RING_EXPAND),
            radius,
            Stroke::new(2., ring_color(ctx)),
            StrokeKind::Middle,
        );
}

fn concentric_radius(inner: CornerRadius, rect: Rect, expand: f32) -> CornerRadius {
    let max_inner = rect.width().min(rect.height()) * 0.5;
    let out = |r: u8| {
        let effective = f32::from(r).min(max_inner);
        (effective + expand).round().clamp(0., f32::from(u8::MAX)) as u8
    };
    CornerRadius {
        nw: out(inner.nw),
        ne: out(inner.ne),
        sw: out(inner.sw),
        se: out(inner.se),
    }
}

fn fallback_radius(rect: Rect) -> CornerRadius {
    let height = rect.height();
    let r = if height <= 56. {
        height * 0.5 + RING_EXPAND
    } else {
        9.
    };
    CornerRadius::same(r.round().clamp(0., f32::from(u8::MAX)) as u8)
}

fn painted_corner_radius(ctx: &Context, layer_id: LayerId, target: Rect) -> Option<CornerRadius> {
    ctx.graphics(|g| {
        let list = g.get(layer_id)?;
        let mut best: Option<(f32, CornerRadius)> = None;
        for entry in list.all_entries() {
            find_rect_corner_radius(&entry.shape, target, &mut best);
        }
        best.map(|(_, radius)| radius)
    })
}

fn find_rect_corner_radius(shape: &Shape, target: Rect, best: &mut Option<(f32, CornerRadius)>) {
    match shape {
        Shape::Rect(r)
            if r.blur_width == 0.
                && (r.fill.a() > 0 || !r.stroke.is_empty() || r.brush.is_some()) =>
        {
            let d = (r.rect.min - target.min)
                .abs()
                .max((r.rect.max - target.max).abs())
                .max_elem();
            if d <= 3. && best.is_none_or(|(prev, _)| d <= prev) {
                *best = Some((d, r.corner_radius));
            }
        }
        Shape::Vec(shapes) => {
            for child in shapes {
                find_rect_corner_radius(child, target, best);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus_ring(output: &egui::FullOutput) -> egui::epaint::RectShape {
        let colors = [
            egui::Color32::from_rgb(130, 190, 255),
            egui::Color32::from_rgb(0, 90, 200),
        ];
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r) if colors.contains(&r.stroke.color) => Some(r.clone()),
                _ => None,
            })
            .expect("expected keyboard focus ring")
    }

    #[test]
    fn focus_ring_matches_painted_corners_for_text_area_and_tiles() {
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, (mode, text): &mut (u8, String)| {
                let id = match *mode {
                    0 => {
                        ui.add(
                            crate::v2::text_area(ui, text)
                                .desired_rows(6)
                                .desired_width(360.),
                        )
                        .id
                    }
                    1 => {
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(180., 120.), egui::Sense::click());
                        ui.painter()
                            .rect_filled(rect, 10, egui::Color32::from_gray(80));
                        resp.id
                    }
                    _ => ui.add(crate::v2::field(ui, text).desired_width(240.)).id,
                };
                ui.ctx()
                    .data_mut(|d| d.insert_temp(Id::new("focused_id"), id));
                finish_frame(ui.ctx());
            },
            (0u8, String::from("a\nb\nc\nd\ne\nf")),
        );
        crate::v2::enable(&h.ctx, true);
        h.set_size(egui::vec2(480., 300.));

        for (mode, expected) in [(0u8, 20u8), (1u8, 12u8)] {
            h.state_mut().0 = mode;
            h.run_steps(3);
            let id: Id = h.ctx.data(|d| d.get_temp(Id::new("focused_id"))).unwrap();
            h.ctx.memory_mut(|m| m.request_focus(id));
            h.key_press(Key::ArrowDown);
            h.run_steps(2);
            let ring = focus_ring(h.output());
            assert_eq!(
                ring.corner_radius,
                CornerRadius::same(expected),
                "mode {mode}: got {:?}",
                ring.corner_radius
            );
        }

        h.state_mut().0 = 2;
        h.run_steps(3);
        let id: Id = h.ctx.data(|d| d.get_temp(Id::new("focused_id"))).unwrap();
        h.ctx.memory_mut(|m| m.request_focus(id));
        h.key_press(Key::ArrowRight);
        h.run_steps(2);
        let ring = focus_ring(h.output());
        let expected_pill = (ring.rect.height() * 0.5).round() as u8;
        assert!(
            ring.corner_radius.nw.abs_diff(expected_pill) <= 1,
            "single-line field ring should stay pill-shaped: {:?} vs {expected_pill}",
            ring.corner_radius
        );
    }
}
