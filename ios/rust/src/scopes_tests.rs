use super::*;

fn fixture() -> Scopes {
    let mut scopes = Scopes::default();
    scopes.accept([2, 1], vec![0, 0, 0, 255, 255, 255, 255, 255]);
    scopes
}

fn input(events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))),
        events,
        ..Default::default()
    }
}

fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn frame(ctx: &egui::Context, scopes: &mut Scopes, events: Vec<egui::Event>) {
    let _ = ctx.run_ui(input(events), |ui| {
        let area = Rect::from_min_size(pos2(20., 20.), vec2(420., 180.));
        scopes.show(ui, area);
    });
}

#[test]
fn selects_scope_modes_and_clipping_ends_with_touch_targets() {
    let ctx = egui::Context::default();
    tablet::style(&ctx);
    let mut scopes = fixture();
    scopes.open = true;
    frame(&ctx, &mut scopes, vec![]);
    assert!(scopes.histogram.is_some());
    let click = |scopes: &mut Scopes, x, y| {
        let pos = pos2(x, y);
        frame(&ctx, scopes, pointer(pos, true));
        frame(&ctx, scopes, pointer(pos, false));
    };
    click(&mut scopes, 73., 50.);
    assert_eq!(scopes.view, View::Luma);
    click(&mut scopes, 277., 50.);
    assert_eq!(scopes.view, View::Waveform);
    assert!(scopes.waveform.is_some());
    click(&mut scopes, 167., 50.);
    assert_eq!(scopes.view, View::Rgb);
    click(&mut scopes, 90., 98.);
    assert_eq!(
        scopes.sticky,
        ClipModes {
            shadow: true,
            highlight: false
        }
    );
    click(&mut scopes, 226., 98.);
    assert_eq!(
        scopes.sticky,
        ClipModes {
            shadow: true,
            highlight: true
        }
    );
    click(&mut scopes, 226., 98.);
    frame(&ctx, &mut scopes, pointer(pos2(365., 98.), true));
    assert!(scopes.holding);
    assert!(scopes.modes(false).highlight);
    frame(&ctx, &mut scopes, pointer(pos2(365., 98.), false));
    assert!(!scopes.holding);
    assert!(!scopes.modes(false).highlight);
}

#[test]
fn keyboard_hold_preserves_independent_sticky_modes() {
    let ctx = egui::Context::default();
    let mut scopes = fixture();
    scopes.sticky.shadow = true;
    for pressed in [true, false] {
        let _ = ctx.run_ui(
            input(vec![egui::Event::Key {
                key: egui::Key::J,
                physical_key: Some(egui::Key::J),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]),
            |ui| {
                assert!(scopes.overlay(ui.ctx(), true).is_some());
                assert_eq!(
                    scopes.clip_key,
                    Some(ClipModes {
                        shadow: true,
                        highlight: pressed
                    })
                );
                assert!(scopes.overlay(ui.ctx(), false).is_none());
            },
        );
    }
}

#[test]
fn new_accepted_pixels_invalidate_scopes_and_overlay() {
    let ctx = egui::Context::default();
    let mut scopes = fixture();
    scopes.open = true;
    scopes.view = View::Waveform;
    scopes.sticky.shadow = true;
    frame(&ctx, &mut scopes, vec![]);
    let clip_id = scopes.overlay(&ctx, true).unwrap().id();
    let waveform_id = scopes.waveform.as_ref().unwrap().id();
    assert_eq!(scopes.histogram.as_ref().unwrap().luma[0], 1);
    frame(&ctx, &mut scopes, vec![]);
    assert_eq!(scopes.overlay(&ctx, true).unwrap().id(), clip_id);
    assert_eq!(scopes.waveform.as_ref().unwrap().id(), waveform_id);
    scopes.accept([2, 1], vec![128, 128, 128, 255, 128, 128, 128, 255]);
    assert!(scopes.histogram.is_none());
    assert!(scopes.waveform.is_none());
    assert!(scopes.clip_key.is_none());
    frame(&ctx, &mut scopes, vec![]);
    assert_eq!(scopes.histogram.as_ref().unwrap().luma[0], 0);
    assert_eq!(scopes.histogram.as_ref().unwrap().luma[128], 2);
    assert_ne!(scopes.waveform.as_ref().unwrap().id(), waveform_id);
    assert_eq!(scopes.overlay(&ctx, true).unwrap().id(), clip_id);
    scopes.clear();
    assert!(scopes.overlay(&ctx, true).is_none());
}

#[test]
fn dock_preserves_photo_space_in_portrait_landscape_and_split_view() {
    let scopes = Scopes {
        open: true,
        ..Default::default()
    };
    for size in [
        vec2(834., 1194.),
        vec2(1194., 834.),
        vec2(375., 1024.),
        vec2(500., 800.),
        vec2(1024., 440.),
    ] {
        let content = Rect::from_min_size(pos2(0., 0.), size);
        let layout = tablet::TabletLayout::new(content, true, true);
        let (photo, dock) = scopes.layout(layout.canvas);
        assert!(layout.canvas.contains_rect(photo), "{size:?}");
        assert!(layout.canvas.contains_rect(dock), "{size:?}");
        assert!(photo.width() >= 56.0 && photo.height() >= 44.0, "{size:?}");
        assert!(dock.width() >= 250.0 && dock.height() >= 130.0, "{size:?}");
        assert!(!photo.intersects(dock));
    }
}

#[test]
fn changing_photos_carries_view_options_without_old_diagnostics() {
    let mut first = fixture();
    first.open = true;
    first.view = View::Waveform;
    first.sticky.highlight = true;
    first.holding = true;
    let mut next = Scopes::default();
    next.restore_options(first.options());
    assert!(next.open);
    assert_eq!(next.view, View::Waveform);
    assert_eq!(
        next.modes(false),
        ClipModes {
            shadow: false,
            highlight: true
        }
    );
    assert!(next.image.is_none());
    assert!(next.histogram.is_none());
    assert!(next.waveform.is_none());
}

#[test]
fn short_windows_make_room_for_scope_controls_before_allocating_the_dock() {
    let scopes = Scopes {
        open: true,
        ..Default::default()
    };
    for size in [vec2(500., 440.), vec2(320., 360.)] {
        let content = Rect::from_min_size(pos2(0., 0.), size);
        let mut layout = tablet::TabletLayout::new(content, true, true);
        assert!(scopes.needs_more_canvas(layout.canvas));
        layout = scopes.fit_layout(content, layout);
        let (photo, dock) = scopes.layout(layout.canvas);
        assert!(layout.canvas.contains_rect(dock));
        assert!(dock.height() >= 138.0 && dock.width() >= 250.0);
        assert!(photo.height() >= 44.0 && photo.width() >= 56.0);
        assert!(!photo.intersects(dock));
    }
}

#[test]
fn smallest_window_uses_an_overlaid_inspectable_scope_panel() {
    let scopes = Scopes {
        open: true,
        ..Default::default()
    };
    let content = Rect::from_min_size(pos2(0., 0.), vec2(320., 300.));
    let layout = scopes.fit_layout(content, tablet::TabletLayout::new(content, false, true));
    let (photo, dock) = scopes.layout(layout.canvas);
    assert_eq!(photo, layout.canvas);
    assert_eq!(dock, layout.canvas);
    assert!(dock.height() >= 138.0);
}
