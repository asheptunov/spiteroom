use std::cell::RefCell;

use eframe::egui::{self, Context, Pos2, Vec2};

pub(crate) enum TrackpadGesture {
    Pan { anchor: Pos2, delta: Vec2 },
    Pinch { anchor: Pos2, scale: f32 },
}

struct TrackpadInput {
    context: Option<Context>,
    pending: Vec<TrackpadGesture>,
}

thread_local! {
    // UIKit gesture actions and eframe's UI both run on the main thread.
    static INPUT: RefCell<TrackpadInput> = const { RefCell::new(TrackpadInput {
        context: None,
        pending: Vec::new(),
    }) };
}

pub(crate) fn set_context(ctx: &Context) {
    INPUT.with_borrow_mut(|input| input.context = Some(ctx.clone()));
}

pub(crate) fn drain(ctx: &Context) -> Vec<TrackpadGesture> {
    let mut pending = INPUT.with_borrow_mut(|input| std::mem::take(&mut input.pending));
    // UIKit points already account for the device scale. Apply egui's UI zoom.
    let egui_points = ctx.zoom_factor().recip();
    for gesture in &mut pending {
        match gesture {
            TrackpadGesture::Pan { anchor, delta } => {
                *anchor *= egui_points;
                *delta *= egui_points;
            }
            TrackpadGesture::Pinch { anchor, .. } => *anchor *= egui_points,
        }
    }
    pending
}

fn enqueue(gesture: TrackpadGesture) {
    let repaint = INPUT.with_borrow_mut(|input| {
        let repaint = if input.pending.is_empty() {
            input.context.clone()
        } else {
            None
        };
        input.pending.push(gesture);
        repaint
    });
    if let Some(ctx) = repaint {
        ctx.request_repaint();
    }
}

#[no_mangle]
extern "C" fn spiteroom_trackpad_pan(x: f64, y: f64, dx: f64, dy: f64) {
    let anchor = egui::pos2(x as f32, y as f32);
    // Move the photo in the scrollbar direction, as on the desktop with
    // Natural scrolling disabled. UIKit already aligned the axes to the view.
    let delta = -egui::vec2(dx as f32, dy as f32);
    if anchor.is_finite() && delta.is_finite() && delta != Vec2::ZERO {
        enqueue(TrackpadGesture::Pan { anchor, delta });
    }
}

#[no_mangle]
extern "C" fn spiteroom_trackpad_pinch(x: f64, y: f64, scale: f64) {
    let anchor = egui::pos2(x as f32, y as f32);
    let scale = scale as f32;
    if anchor.is_finite() && scale.is_finite() && scale > 0.0 && scale != 1.0 {
        enqueue(TrackpadGesture::Pinch { anchor, scale });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trackpad_pan_moves_the_photo_against_the_scroll_vector() {
        let ctx = Context::default();
        let anchor = egui::pos2(23.0, 46.0);
        for (dx, dy) in [(0.0, -41.0), (36.0, 0.0), (0.0, 50.0), (-32.0, 0.0)] {
            spiteroom_trackpad_pan(anchor.x.into(), anchor.y.into(), dx, dy);
            let pending = drain(&ctx);
            let [TrackpadGesture::Pan {
                anchor: event_anchor,
                delta,
            }] = pending.as_slice()
            else {
                panic!("expected one trackpad pan");
            };
            assert_eq!(*event_anchor, anchor);
            assert_eq!(*delta, egui::vec2(-dx as f32, -dy as f32));
        }

        spiteroom_trackpad_pinch(anchor.x.into(), anchor.y.into(), 1.25);
        let pending = drain(&ctx);
        let [TrackpadGesture::Pinch {
            anchor: event_anchor,
            scale,
        }] = pending.as_slice()
        else {
            panic!("expected one trackpad pinch");
        };
        assert_eq!(*event_anchor, anchor);
        assert_eq!(*scale, 1.25);
    }
}
