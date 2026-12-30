use super::*;
use egui::{Event, RawInput};

fn frame(ctx: &Context, time: f64, pos: Pos2) {
    let _ = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 800.))),
            time: Some(time),
            events: vec![Event::PointerMoved(pos)],
            ..Default::default()
        },
        |ui| {
            show(
                ui,
                true,
                ["Info", "Scopes", "Adjust", "Photos"],
                false,
                false,
                [true; 4],
                |_, ui| {
                    ui.label("Control");
                },
            );
        },
    );
}

#[test]
fn all_panel_lenses_respond_to_hover_and_escape() {
    for side in PHOTO[..8].iter().copied() {
        let ctx = Context::default();
        crate::v2::lenses::restore(
            &ctx,
            crate::v2::lenses::Options {
                hover_open: true,
                ..Default::default()
            },
        );
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1000., 800.));
        let pos = side.anchor(rect, inset(rect, true));
        frame(&ctx, 0., rect.center());
        frame(&ctx, 0.1, pos);
        assert!(!state(&ctx).open(side));
        frame(&ctx, 0.3, pos);
        if side == Side::Crop {
            assert!(!state(&ctx).open(side));
            continue;
        }
        assert!(state(&ctx).open(side), "{side:?}");
        assert!(escape(&ctx));
        frame(&ctx, 0.4, pos);
        frame(&ctx, 0.7, pos);
        assert!(!state(&ctx).open(side));
    }
}

#[test]
fn departure_grace_cancels_on_reentry_then_expires() {
    let ctx = Context::default();
    crate::v2::lenses::restore(
        &ctx,
        crate::v2::lenses::Options {
            hover_open: true,
            ..Default::default()
        },
    );
    let away = pos2(340., 400.);
    let edit = pos2(955., 400.);
    for (time, pos) in [
        (0., away),
        (0.1, edit),
        (0.3, edit),
        (0.5, edit),
        (0.6, away),
        (0.8, edit),
        (1., away),
    ] {
        frame(&ctx, time, pos);
    }
    assert!(state(&ctx).open(Side::Right));
    frame(&ctx, 1.4, away);
    assert!(!state(&ctx).open(Side::Right));
}

#[test]
fn all_pins_survive_other_panels_and_quick_exit() {
    let ctx = Context::default();
    let mut s = Reveal {
        pinned: [true; 9],
        ..Default::default()
    };
    for side in arc::panels() {
        assert!(s.open(side));
        s.dismiss(side);
        assert!(!s.open(side));
    }
    ctx.data_mut(|d| d.insert_temp(Id::new("quick collapse"), true));
    store(
        &ctx,
        Reveal {
            active: Some(Side::Right),
            ..Default::default()
        },
    );
    frame(&ctx, 1., pos2(340., 400.));
    assert!(!state(&ctx).open(Side::Right));
}
#[test]
fn escape_closes_edit_before_pinned_scopes() {
    let ctx = Context::default();
    store(
        &ctx,
        Reveal {
            active: Some(Side::Right),
            pinned: [false, true, false, false, false, false, false, false, false],
            ..Default::default()
        },
    );
    assert!(escape(&ctx));
    assert!(state(&ctx).open(Side::Top));
    assert!(escape(&ctx));
    assert!(!escape(&ctx));
}

#[test]
fn four_arcs_have_matching_clearance_and_horizontal_history() {
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.));
    let at = |s: Side| s.anchor(rect, inset(rect, true));
    for group in [
        [Side::Masks, Side::Left, Side::Versions],
        [Side::Crop, Side::Right, Side::Detail],
        [Side::Undo, Side::Top, Side::Redo],
        [Side::Previous, Side::Bottom, Side::Next],
    ] {
        let [a, b, c] = group.map(at);
        assert_eq!(a.distance(b), b.distance(c));
        assert!(a.distance(b) > 62.);
    }
    assert_eq!(at(Side::Undo).y, at(Side::Redo).y);
    assert_eq!(at(Side::Masks).x - at(Side::Left).x, 4.);
}
#[test]
fn gallery_arc_and_click_only() {
    let ctx = Context::default();
    let r = Rect::from_min_size(Pos2::ZERO, vec2(1000., 800.));
    let at = |side| Reveal::default().location(&ctx, side, r, inset(r, true), false);
    assert_eq!(at(Side::Bottom).y, at(Side::Next).y);
    assert!(at(Side::Bottom).y < at(Side::Add).y);
    crate::v2::lenses::restore(
        &ctx,
        crate::v2::lenses::Options {
            hover_open: false,
            ..Default::default()
        },
    );
    for time in [0., 0.1, 0.4] {
        frame(&ctx, time, at(Side::Right));
    }
    assert!(!state(&ctx).open(Side::Right));
}
#[test]
fn exclusive_edits_require_a_click() {
    for side in [
        Side::Left,
        Side::Masks,
        Side::Versions,
        Side::Right,
        Side::Detail,
        Side::Crop,
        Side::Next,
        Side::Undo,
    ] {
        assert!(side.tooltip_only(true, true, false));
    }
    assert!(!Side::Right.tooltip_only(true, false, true));
    assert!(Side::Versions.tooltip_only(true, false, true));
    // Photos ends masking to switch photos. Info only shows, so it may hover open.
    assert!(Side::Bottom.tooltip_only(true, false, true));
    assert!(!Side::Left.tooltip_only(true, false, true));
}

#[test]
fn resize_short_panels_uses_manual_height_until_double_click() {
    for side in [Side::Masks, Side::Right] {
        let ctx = Context::default();
        let outer = Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.));
        let dims = side.id().with(("panel dimensions", true));
        let mut rect = Rect::NOTHING;
        let mut draw = |events| {
            let _ = ctx.run_ui(
                RawInput {
                    screen_rect: Some(outer),
                    events,
                    ..Default::default()
                },
                |_| {
                    rect = panel::show(
                        &ctx,
                        panel::Surface {
                            parent: None,
                            widget: side.id(),
                            outer,
                            anchor: side.anchor(outer, inset(outer, true)),
                            side,
                            photo: true,
                            label: "Panel",
                            t: 1.,
                            open: true,
                        },
                        &mut Reveal::default(),
                        &mut |_, ui| {
                            ui.add_space(120.);
                        },
                    );
                },
            );
            rect
        };
        draw(vec![]);
        let fit = draw(vec![]);
        let grip = fit.center_bottom() - vec2(0., 5.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        draw(vec![Event::PointerMoved(grip)]);
        draw(vec![button(grip, true)]);
        let end = grip + vec2(0., 60.);
        draw(vec![Event::PointerMoved(end)]);
        draw(vec![button(end, false)]);
        let dragged = draw(vec![]);
        assert!(
            dragged.height() > fit.height() + 80.,
            "{side:?} {fit:?} {dragged:?}"
        );
        assert_eq!(dragged.width(), fit.width());
        ctx.data_mut(|d| d.insert_temp(dims, vec2(fit.width() - 32., 490.)));
        draw(vec![]);
        let large = draw(vec![]);
        assert!((large.height() - 522.).abs() < 2., "{side:?} {large:?}");
        let pos = large.center_bottom() - vec2(0., 5.);
        draw(vec![Event::PointerMoved(pos)]);
        let mut events = vec![];
        for pressed in [true, false, true, false] {
            events.push(Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
        draw(events);
        assert!(ctx.data(|d| d.get_temp::<Vec2>(dims).is_none()), "{side:?}");
        let after = draw(vec![]);
        assert!(
            (fit.height() - after.height()).abs() < 2.,
            "{side:?} {fit:?} {after:?}"
        );
    }
}
