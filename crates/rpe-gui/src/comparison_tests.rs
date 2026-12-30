use super::*;
use crate::smoke_helpers::{app_with_photos, drag_pointer, primary_clicks};
use egui::{pos2, vec2};
use egui_kittest::{kittest::Queryable, Harness};

fn side(ctx: &Context, label: &str, [w, h]: [usize; 2]) -> Side {
    let texture = crate::textures::rgba_to_texture(ctx, label, [w, h], &vec![255; 4 * w * h]);
    Side {
        label: label.into(),
        texture: Some(texture),
        full: vec2(w as f32, h as f32) * 500.,
        error: None,
    }
}

#[test]
fn only_overlapping_versions_borrow_the_working_frame() {
    let working = DevelopSettings {
        orientation: Some(Orientation::Rotate90),
        crop: Some(Crop {
            x: 0.2,
            y: 0.1,
            width: 0.6,
            height: 0.5,
            angle: 8.,
        }),
        exposure: 1.5,
        ..Default::default()
    };
    let other = DevelopSettings {
        crop: Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.4,
            height: 0.6,
            angle: -5.,
        }),
        saturation: -70.,
        ..Default::default()
    };
    let original = Reference::original(4, &working);
    assert_eq!(original.settings.crop, working.crop);
    assert_eq!(original.settings.orientation, working.orientation);
    assert_eq!(original.settings.exposure, 0.);
    for shell in [Split, Single, Wipe] {
        let r = Reference::version(9, other.clone(), ["A".into(), "B".into()], &working, shell);
        let framing = if shell == Split { &other } else { &working };
        assert_eq!(r.settings.orientation, framing.orientation);
        assert_eq!(r.settings.crop, framing.crop);
        assert_eq!(r.labels[0].contains("Current crop"), shell != Split);
        assert_eq!(r.labels[1], "B");
        assert_eq!(r.settings.saturation, other.saturation);
        assert_eq!(r.settings.exposure, other.exposure);
    }
}

#[test]
fn pan_and_relative_zoom_follow_one_point_across_modes_and_rotations() {
    let full = [vec2(2000., 3000.), vec2(6000., 4000.)];
    let mut zoom = zoom::PreviewZoom::default();
    let area = Rect::from_min_size(pos2(42., 12.), vec2(900., 600.));
    zoom::linked(&mut zoom, [area; 2], full, 1.);
    zoom.zoom_by(2., None);
    zoom.pan(vec2(90., -60.));
    let center = zoom.center();
    assert_ne!(center, Vec2::splat(0.5));
    for size in [vec2(900., 600.), vec2(600., 900.)] {
        let bounds = Rect::from_min_size(area.min, size);
        for shell in [Split, Single, Wipe] {
            let rooms = canvas::rooms(bounds, shell);
            if shell == Split {
                assert_eq!(rooms[0].right() < rooms[1].left(), size.x > size.y);
                assert_eq!(rooms[0].bottom() < rooms[1].top(), size.x < size.y);
            }
            let rects = zoom::linked(&mut zoom, rooms, full, 1.);
            for i in 0..2 {
                let point = (rooms[i].center() - rects[i].min) / rects[i].size();
                assert!((point - center).length() < 1e-5);
                let fit = zoom::fit_rect(rooms[i], full[i]);
                assert!((rects[i].size() - 2. * fit.size()).length() < 0.01);
            }
        }
    }
}

#[test]
fn clipping_target_follows_only_the_edited_pixels_even_if_reference_fails() {
    let ctx = Context::default();
    let (app, _) = app_with_photos(1);
    let mut zoom = zoom::PreviewZoom::default();
    let mut sides = [side(&ctx, "A", [6, 4]), side(&ctx, "B", [6, 4])];
    sides[0].texture = None;
    for (shell, before) in [
        (Single, true),
        (Single, false),
        (Wipe, false),
        (Split, false),
    ] {
        let mut compare = BeforeAfter {
            shell,
            toggled_before: before,
            ..Default::default()
        };
        let out = ctx.run_ui(Default::default(), |ui| {
            let area = ui.available_rect_before_wrap();
            let view = canvas::show(
                ui,
                &sides,
                &mut compare,
                &mut zoom,
                &app.settings_flow.keymap,
                canvas::Interaction::Editor,
                false,
            );
            if before {
                assert!(view.edited.is_none());
            } else {
                let (image, clip) = view.edited.unwrap();
                match shell {
                    Single => assert_eq!(clip, area),
                    Wipe => assert_eq!(clip.left(), image.center().x),
                    Split => assert!(!clip.contains(area.center())),
                }
            }
        });
        if before || shell != Single {
            let message = sides[0].error.as_deref().unwrap_or("Loading…");
            assert!(out
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==message)));
        }
        sides[0].error = Some("Cannot open A".into());
    }
}

fn gallery(mixed: bool) -> Harness<'static, RpeApp> {
    let (mut app, ids) = app_with_photos(2);
    app.session.enter_module(Module::Library);
    app.session.select(ids);
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx();

            let sides = [
                side(ctx, "Portrait", [4, 6]),
                side(ctx, "Second", if mixed { [6, 4] } else { [4, 6] }),
            ];
            pair(app, ui, Id::new("pair"), sides, false);
        },
        app,
    );
    v2::enable(&h.ctx, true);
    h.set_size(vec2(850., 600.));
    h.run();
    h
}

#[test]
fn mismatched_proportions_block_wipe_and_overlay_click_and_hold_preserve_selection() {
    let mut h = gallery(true);
    let id = Id::new("pair");
    let selected = h.state().session.selection().to_vec();
    h.get_by_label("Wipe needs two photos with the same proportions.");
    let wipe = h.get_by_label("Wipe").rect().center();
    primary_clicks(&mut h, wipe, 1);
    assert_eq!(mode(&h.ctx, id).shell, Split);
    let overlay = h.get_by_label("Overlay").rect().center();
    primary_clicks(&mut h, overlay, 1);
    assert_eq!(mode(&h.ctx, id).shell, Single);
    let click = pos2(420., 290.);
    primary_clicks(&mut h, click, 1);
    assert_eq!(mode(&h.ctx, id).display(), DisplayImage::Before);
    primary_clicks(&mut h, click, 1);
    assert_eq!(mode(&h.ctx, id).display(), DisplayImage::After);
    for pressed in [true, false] {
        h.event(egui::Event::Key {
            key: egui::Key::Backslash,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        });
        h.run();
        assert_eq!(mode(&h.ctx, id).holding_before, pressed);
    }
    assert_eq!(h.state().session.selection(), selected);
}

#[test]
fn wipe_handle_drags_in_the_visible_frame() {
    let mut h = gallery(false);
    let id = Id::new("pair");
    let wipe = h.get_by_label("Wipe").rect().center();
    primary_clicks(&mut h, wipe, 1);
    assert_eq!(mode(&h.ctx, id).shell, Wipe);
    drag_pointer(&mut h, pos2(425., 310.), pos2(500., 310.));
    assert!(mode(&h.ctx, id).wipe > 0.6);
}
