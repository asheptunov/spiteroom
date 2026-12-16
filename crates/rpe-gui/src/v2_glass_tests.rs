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
                ["Filmstrip", "Scopes", "Edit", "Rate"],
                |_, ui| {
                    ui.label("Control");
                },
            );
        },
    );
}

#[test]
fn all_four_lenses_respond_to_hover_and_escape() {
    for side in SIDES {
        let ctx = Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1000., 800.));
        let pos = side.anchor(rect, inset(rect, true));
        frame(&ctx, 0., rect.center());
        frame(&ctx, 0.1, pos);
        assert!(!state(&ctx).open(side));
        frame(&ctx, 0.3, pos);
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
    let away = pos2(500., 400.);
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
fn escape_closes_edit_before_pinned_scopes() {
    let ctx = Context::default();
    store(
        &ctx,
        Reveal {
            active: Some(Side::Right),
            pinned: true,
            ..Default::default()
        },
    );
    assert!(escape(&ctx));
    assert!(state(&ctx).open(Side::Top));
    assert!(escape(&ctx));
    assert!(!escape(&ctx));
}
