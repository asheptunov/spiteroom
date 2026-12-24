//! Keyboard focus shared by every surface (#601): which surfaces are no Tab
//! stop, which windows are modal, and the ring drawn around the focused control.
use egui::{Context, Event, Id, InnerResponse, InputState, Key, LayerId, Stroke, StrokeKind};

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

/// One ring for every other control, painted or standard.
fn ring(ctx: &Context) {
    let Some(r) = ctx
        .memory(|m| m.focused())
        .filter(|&id| ctx.data(|d| d.get_temp(Id::new("own outline"))) != Some(id))
        .and_then(|id| ctx.read_response(id))
    else {
        return;
    };
    if !r.interact_rect.is_positive() {
        return;
    }
    let color = if crate::v2::light(ctx) {
        egui::Color32::from_rgb(0, 90, 200)
    } else {
        egui::Color32::from_rgb(130, 190, 255)
    };
    // Round controls and pills stay round. Tiles and fields keep soft corners.
    let height = r.rect.height();
    let radius = if height <= 56. { height / 2. } else { 9. };
    ctx.layer_painter(r.layer_id)
        .with_clip_rect(r.interact_rect.expand(4.))
        .rect_stroke(
            r.rect.expand(2.),
            radius,
            Stroke::new(2., color),
            StrokeKind::Middle,
        );
}
