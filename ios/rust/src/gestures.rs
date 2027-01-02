use std::cell::RefCell;

use eframe::egui::{self, Context, Pos2, Vec2};

pub(crate) enum TrackpadGesture {
    Pan { anchor: Pos2, delta: Vec2 },
    Pinch { anchor: Pos2, scale: f32 },
}

struct NativeInput {
    context: Option<Context>,
    pending: Vec<TrackpadGesture>,
    keys: Vec<egui::Event>,
}

thread_local! {
    // UIKit gesture actions and eframe's UI both run on the main thread.
    static INPUT: RefCell<NativeInput> = const { RefCell::new(NativeInput {
        context: None,
        pending: Vec::new(),
        keys: Vec::new(),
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

/// Drain every native gesture every frame, including Gallery and the loading
/// view. UIKit's indirect scroll recognizer bypasses winit's mouse-wheel path.
/// Canvas input uses the anchored transform; all other scrolling goes through
/// egui's normal ScrollArea handling at the gesture's original pointer.
pub(crate) fn route_trackpad(
    ctx: &Context,
    raw: &mut egui::RawInput,
    canvas: Option<(egui::Rect, egui::LayerId)>,
) -> Vec<TrackpadGesture> {
    let mut photo = Vec::new();
    let direct_touch = ctx.input(|input| input.pointer.any_down())
        || raw
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Touch { .. }));
    for gesture in drain(ctx) {
        let anchor = match gesture {
            TrackpadGesture::Pan { anchor, .. } | TrackpadGesture::Pinch { anchor, .. } => anchor,
        };
        let over_canvas = canvas.is_some_and(|(area, layer)| {
            area.contains(anchor) && ctx.layer_id_at(anchor).is_none_or(|top| top == layer)
        });
        if over_canvas {
            photo.push(gesture);
        } else if let TrackpadGesture::Pan { delta, .. } = gesture {
            if !direct_touch {
                raw.events.push(egui::Event::PointerMoved(anchor));
                raw.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta,
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
    }
    photo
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

/// Restore physical keyboard commands that winit's iOS UIKeyInput path does
/// not expose. Feed them before egui's input pass so focus and text widgets
/// get the same events as the Develop command handler.
pub(crate) fn append_key_events(raw: &mut egui::RawInput) {
    INPUT.with_borrow_mut(|input| raw.events.append(&mut input.keys));
}

#[no_mangle]
extern "C" fn spiteroom_key_command(code: u32, flags: u32) {
    use egui::Key;
    let key = match code {
        1 => Key::ArrowLeft,
        2 => Key::ArrowRight,
        3 => Key::ArrowUp,
        4 => Key::ArrowDown,
        5 => Key::Tab,
        6 => Key::Escape,
        7 => Key::Enter,
        8 => Key::Space,
        9 => Key::Equals,
        10 => Key::Plus,
        11 => Key::Minus,
        100..=227 => {
            let Some(key) = char::from_u32(code - 100)
                .and_then(|character| Key::from_name(&character.to_string()))
            else {
                return;
            };
            key
        }
        _ => return,
    };
    let modifiers = egui::Modifiers {
        shift: flags & 1 != 0,
        ctrl: flags & 2 != 0,
        alt: flags & 4 != 0,
        mac_cmd: flags & 8 != 0,
        command: flags & 8 != 0,
    };
    let ctx = INPUT.with_borrow_mut(|input| {
        input.keys.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        });
        if key == Key::Space && modifiers == egui::Modifiers::NONE {
            input.keys.push(egui::Event::Text(" ".into()));
        }
        input.keys.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        });
        input.context.clone()
    });
    if let Some(ctx) = ctx {
        ctx.request_repaint();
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

    #[test]
    fn native_key_commands_enter_raw_input_as_balanced_key_events() {
        let mut raw = egui::RawInput::default();
        spiteroom_key_command(5, 1); // Shift-Tab
        spiteroom_key_command(9, 8); // Command-Equals
        spiteroom_key_command(100 + u32::from(b'e'), 8); // Command-E
        append_key_events(&mut raw);
        let keys = raw
            .events
            .iter()
            .map(|event| {
                let egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } = event
                else {
                    panic!("expected key event");
                };
                (*key, *pressed, *modifiers)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec![
                (egui::Key::Tab, true, egui::Modifiers::SHIFT),
                (egui::Key::Tab, false, egui::Modifiers::SHIFT),
                (
                    egui::Key::Equals,
                    true,
                    egui::Modifiers {
                        command: true,
                        ..egui::Modifiers::MAC_CMD
                    }
                ),
                (
                    egui::Key::Equals,
                    false,
                    egui::Modifiers {
                        command: true,
                        ..egui::Modifiers::MAC_CMD
                    }
                ),
                (
                    egui::Key::E,
                    true,
                    egui::Modifiers {
                        command: true,
                        ..egui::Modifiers::MAC_CMD
                    }
                ),
                (
                    egui::Key::E,
                    false,
                    egui::Modifiers {
                        command: true,
                        ..egui::Modifiers::MAC_CMD
                    }
                ),
            ]
        );
        raw.events.clear();
        append_key_events(&mut raw);
        assert!(raw.events.is_empty());
    }

    #[test]
    fn every_trackpad_pan_has_one_destination_and_gallery_never_leaks_into_develop() {
        let ctx = Context::default();
        let canvas = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(300.0, 300.0));
        let surface = Some((canvas, egui::LayerId::background()));
        let mut raw = egui::RawInput::default();
        spiteroom_trackpad_pan(50.0, 50.0, 0.0, 20.0);
        spiteroom_trackpad_pan(400.0, 50.0, 0.0, 20.0);
        let gestures = route_trackpad(&ctx, &mut raw, surface);
        assert_eq!(gestures.len(), 1);
        assert!(matches!(raw.events.as_slice(), [
            egui::Event::PointerMoved(anchor),
            egui::Event::MouseWheel { delta, .. }
        ] if *anchor == egui::pos2(400.0, 50.0) && *delta == egui::vec2(0.0, -20.0)));
        raw.events.clear();
        spiteroom_trackpad_pan(50.0, 50.0, 0.0, 20.0);
        assert!(route_trackpad(&ctx, &mut raw, None).is_empty());
        assert_eq!(raw.events.len(), 2);
        raw.events.clear();
        assert!(route_trackpad(&ctx, &mut raw, surface).is_empty());
        assert!(raw.events.is_empty());
    }
}
