use super::*;
use egui::{Event, RawInput};

const WINDOW: Vec2 = vec2(1280., 820.);

/// Draw the lenses and tall panels a few times, so every animation settles.
fn draw(ctx: &Context, mode: Mode, size: Vec2, time: &mut f64, events: Vec<Event>) -> Rect {
    let mut events = Some(events);
    let mut canvas = Rect::NOTHING;
    for _ in 0..12 {
        *time += 0.1;
        let _ = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(*time),
                events: events.take().unwrap_or_default(),
                ..Default::default()
            },
            |ui| {
                canvas = canvas_inset(ctx, ui.max_rect(), mode);
                let labels = ["Info", "Scopes", "Adjust", "Photos"];
                show(
                    ui,
                    mode,
                    labels,
                    false,
                    false,
                    [true; 4],
                    |side, ui: &mut Ui| {
                        ui.add_space(if matches!(side, Side::Top | Side::Bottom | Side::Masks) {
                            60.
                        } else {
                            900.
                        });
                    },
                );
            },
        );
    }
    canvas
}

fn pin(ctx: &Context, photo: bool, sides: &[Side]) {
    let mut pins = [false; 9];
    for &side in sides {
        pins[side as usize] = true;
    }
    layout::record(ctx, photo, pins);
}

fn opened(mode: Mode, size: Vec2, sides: &[Side]) -> (Context, Rect, Rect) {
    let ctx = Context::default();
    let mut time = 0.;
    let plain = draw(&ctx, mode, size, &mut time, vec![]);
    pin(&ctx, mode == Mode::Photo, sides);
    ctx.data_mut(|d| d.remove::<bool>(key().with("mode")));
    let room = draw(&ctx, mode, size, &mut time, vec![]);
    (ctx, plain, room)
}

fn landscape(room: Rect) -> f32 {
    room.width().min(room.height() * 1.5)
}

#[test]
fn one_panel_beside_a_landscape_photo_leaves_its_size_alone() {
    for side in PHOTO[..8].iter().copied().filter(|s| s.beside()) {
        // Crop closes itself unless the crop tool is active.
        if side == Side::Crop {
            continue;
        }
        let (ctx, plain, room) = opened(Mode::Photo, WINDOW, &[side]);
        let panel = outline(&ctx, Mode::Photo, side).unwrap();
        assert!(!room.intersects(panel), "{side:?} {room:?} {panel:?}");
        assert!(
            landscape(room) > landscape(plain) * 0.99,
            "{side:?} {plain:?} {room:?}"
        );
    }
}

#[test]
fn panels_on_every_side_stay_clear_of_the_photo_and_of_each_other() {
    let sides = [Side::Left, Side::Right, Side::Top, Side::Bottom];
    let (ctx, _, room) = opened(Mode::Photo, WINDOW, &sides);
    let panels = sides.map(|s| outline(&ctx, Mode::Photo, s).unwrap());
    for (i, panel) in panels.iter().enumerate() {
        assert!(!room.intersects(*panel), "{:?}", sides[i]);
        for other in &panels[i + 1..] {
            assert!(!panel.intersects(*other), "{panel:?} {other:?}");
        }
    }
    assert!(room.width() > WINDOW.x * 0.35);
}

#[test]
fn neighbors_move_to_either_end_of_the_panel_that_replaced_a_lens() {
    let outer = Rect::from_min_size(Pos2::ZERO, WINDOW);
    for (open, above, below) in [
        (Side::Left, Side::Masks, Side::Versions),
        (Side::Masks, Side::Left, Side::Versions),
        (Side::Detail, Side::Crop, Side::Right),
    ] {
        let (ctx, _, _) = opened(Mode::Photo, WINDOW, &[open]);
        let panel = outline(&ctx, Mode::Photo, open).unwrap();
        let at = |s| state(&ctx).location(&ctx, s, outer, inset(outer, true), true);
        let radius = 23.;
        assert!(at(above).y + radius < panel.top(), "{open:?}");
        assert!(at(below).y - radius > panel.bottom(), "{open:?}");
        assert!(
            at(above).y - radius > 59.,
            "{open:?} {:?} {panel:?}",
            at(above)
        );
        assert!(at(below).y + radius < outer.bottom());
        assert!(!panel.contains(at(above)) && !panel.contains(at(below)));
        // The panel took over the column that the lens stood in.
        assert!((panel.left() - 8.).abs() < 1. || (panel.right() - 1272.).abs() < 1.);
    }
}

#[test]
fn grids_make_room_only_for_panels_kept_open() {
    for mode in [Mode::Gallery, Mode::Import] {
        let ctx = Context::default();
        let mut time = 0.;
        let plain = draw(&ctx, mode, WINDOW, &mut time, vec![]);
        let save = |s: Reveal| {
            if mode == Mode::Import {
                ctx.data_mut(|d| d.insert_temp(key().with("import"), s));
            } else {
                store(&ctx, s);
            }
        };
        save(Reveal {
            active: Some(Side::Right),
            direct: true,
            ..Default::default()
        });
        assert_eq!(draw(&ctx, mode, WINDOW, &mut time, vec![]), plain);
        let mut s = Reveal::default();
        s.pinned[Side::Left as usize] = true;
        s.pinned[Side::Right as usize] = true;
        save(s);
        let room = draw(&ctx, mode, WINDOW, &mut time, vec![]);
        for side in [Side::Left, Side::Right] {
            assert!(!room.intersects(outline(&ctx, mode, side).unwrap()));
        }
        assert!(room.width() > 400., "{room:?}");
    }
}

#[test]
fn a_narrow_window_gives_up_the_left_panels_room_first() {
    let sides = [Side::Left, Side::Right];
    let (ctx, plain, room) = opened(Mode::Photo, vec2(1000., 800.), &sides);
    let right = outline(&ctx, Mode::Photo, Side::Right).unwrap();
    assert!(room.right() < right.left());
    assert!(room.left() <= plain.left());
    let (_, plain, room) = opened(Mode::Photo, vec2(640., 480.), &sides);
    assert_eq!(plain, room);
}

#[test]
fn a_short_window_moves_neighbors_beside_the_panel() {
    let size = vec2(1000., 440.);
    let outer = Rect::from_min_size(Pos2::ZERO, size);
    let (ctx, _, _) = opened(Mode::Photo, size, &[Side::Left]);
    let panel = outline(&ctx, Mode::Photo, Side::Left).unwrap();
    for side in [Side::Masks, Side::Versions] {
        let at = state(&ctx).location(&ctx, side, outer, inset(outer, true), true);
        assert!(at.x - 23. > panel.right() && outer.contains(at), "{at:?}");
    }
}

#[test]
fn a_notice_keeps_clear_of_a_right_panel_and_its_neighbors() {
    let (ctx, _, _) = opened(Mode::Photo, WINDOW, &[Side::Right]);
    let panel = outline(&ctx, Mode::Photo, Side::Right).unwrap();
    let [x, y] = notice_corner(&ctx, 74.);
    assert!(WINDOW.x + x < panel.left());
    assert!(y > 98., "below Scopes and Redo");
    let (ctx, _, _) = opened(Mode::Photo, WINDOW, &[Side::Left]);
    assert_eq!(notice_corner(&ctx, 74.), [-20., 74.]);
}

#[test]
fn a_panel_opened_from_a_displaced_lens_waits_for_the_pointer() {
    let (ctx, _, _) = opened(Mode::Photo, WINDOW, &[Side::Left]);
    let mut time = 10.;
    let outer = Rect::from_min_size(Pos2::ZERO, WINDOW);
    let at = state(&ctx).location(&ctx, Side::Masks, outer, inset(outer, true), true);
    let click = [true, false].map(|pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    });
    let mut frames = |events| draw(&ctx, Mode::Photo, WINDOW, &mut time, events);
    frames(vec![Event::PointerMoved(at)]);
    frames(click.to_vec());
    let mut frame = |event| frames(vec![event]);
    let panel = outline(&ctx, Mode::Photo, Side::Masks).unwrap();
    assert!(!panel.expand(16.).contains(at), "{panel:?} {at:?}");
    frame(Event::PointerMoved(at.lerp(panel.center(), 0.3)));
    assert!(state(&ctx).open(Side::Masks));
    frame(Event::PointerMoved(panel.center()));
    assert!(state(&ctx).open(Side::Masks));
    frame(Event::PointerMoved(outer.center()));
    assert!(!state(&ctx).open(Side::Masks));
}

#[test]
fn the_photo_holds_still_while_a_press_closes_a_panel() {
    let ctx = Context::default();
    let mut time = 0.;
    let plain = draw(&ctx, Mode::Photo, WINDOW, &mut time, vec![]);
    let active = Reveal {
        active: Some(Side::Right),
        direct: true,
        ..Default::default()
    };
    store(&ctx, active);
    let room = draw(&ctx, Mode::Photo, WINDOW, &mut time, vec![]);
    assert!(room.right() < plain.right());
    let pos = room.center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    let press = vec![Event::PointerMoved(pos), button(true)];
    let held = draw(&ctx, Mode::Photo, WINDOW, &mut time, press);
    assert!(!state(&ctx).open(Side::Right));
    assert_eq!(held, room);
    let released = draw(&ctx, Mode::Photo, WINDOW, &mut time, vec![button(false)]);
    assert_eq!(released, plain);
}
