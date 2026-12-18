//! Exercise the V2 canvas with a stable texture and real pointer input.
use super::*;
use crate::smoke_helpers::{app_in_develop, drag_pointer};
use egui::{vec2, Rect};
use egui_kittest::Harness;

fn gallery(crop: Option<Crop>) -> Harness<'static, RpeApp> {
    let (mut app, _) = app_in_develop();
    if let Some(crop) = crop {
        app.enter_crop_mode();
        app.crop_edit_mut().unwrap().crop = crop;
    }
    let mut tex = None;
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("gallery"), true));
            let inner = ui.max_rect().shrink(70.);
            let mut content = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            let after = tex.get_or_insert_with(|| {
                crate::textures::rgba_to_texture(&ctx, "test", [2, 2], &[255; 16])
            });
            app.paint_photo(
                true,
                &mut content,
                &ctx,
                PreviewFrame {
                    full: vec2(3200., 2400.),
                    after_tex: after,
                    before_tex: None,
                    compare: BeforeAfter::default(),
                    clip_source: None,
                    clip_generation: 0,
                },
            );
        },
        app,
    );
    h.set_size(vec2(900., 690.));
    h.run();
    h
}

#[test]
fn zoom_enters_matte_and_fills_window() {
    let mut h = gallery(None);
    let fitted = photo_rect(&h.ctx).unwrap();
    let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(900., 690.));
    assert!(bounds.contains_rect(fitted));
    h.state_mut().preview_state.zoom_mut().toggle(None);
    h.run();
    let zoomed = photo_rect(&h.ctx).unwrap();
    assert!(zoomed.contains_rect(bounds));
    let from = egui::pos2(28., 210.);
    drag_pointer(&mut h, from, from + vec2(36., 35.));
    assert!(photo_rect(&h.ctx).unwrap().left() > zoomed.left());
}

#[test]
fn gallery_pan_moves_print_beneath_fixed_crop() {
    let crop = Crop {
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        angle: 9.,
    };
    let mut h = gallery(Some(crop));
    let image = photo_rect(&h.ctx).unwrap();
    let before = crop::crop_screen_rect(image, &crop);
    drag_pointer(&mut h, before.center(), before.center() + vec2(42., 29.));
    let new = h.state().crop_edit().unwrap().crop;
    assert!(new.x < crop.x && new.y < crop.y);
    let after = crop::crop_screen_rect(photo_rect(&h.ctx).unwrap(), &new);
    assert!(before.center().distance(after.center()) < 0.01);
    assert_eq!(new.angle, crop.angle);
}

#[test]
fn closing_compare_does_not_zoom_the_print_under_the_popup() {
    let mut h = gallery(None);
    let before = photo_rect(&h.ctx).unwrap();
    let pos = before.center();
    egui::Popup::open_id(&h.ctx, egui::Id::new("compare"));
    for pressed in [true, false] {
        h.event(egui::Event::PointerMoved(pos));
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        h.step();
        egui::Popup::close_all(&h.ctx);
    }
    h.run();
    assert!(h.state().preview_state.zoom().is_fit());
    assert_eq!(photo_rect(&h.ctx).unwrap(), before);
    crate::smoke_helpers::primary_clicks(&mut h, pos, 1);
    assert!(!h.state().preview_state.zoom().is_fit());
}

#[test]
fn unchanged_crop_does_not_zoom_on_apply() {
    let mut h = gallery(Some(Crop::default()));
    let before = photo_rect(&h.ctx).unwrap();
    h.state_mut().confirm_crop();
    for _ in 0..12 {
        h.step();
        assert_eq!(photo_rect(&h.ctx).unwrap(), before);
        assert!(h.state().preview_state.zoom().is_fit());
    }
}

#[test]
fn brush_ring_can_extend_above_the_print_into_the_matte() {
    let mut h = gallery(None);
    h.state_mut().enter_mask_mode();
    h.state_mut().mask_edit_mut().unwrap().brush.size = 0.08;
    let photo = photo_rect(&h.ctx).unwrap();
    let pos = photo.center_top() + vec2(0., 2.);
    h.event(egui::Event::PointerMoved(pos));
    h.step();
    h.step();
    let (ring, clip) = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Circle(circle) = &shape.shape {
                if circle.center.distance(pos) < 1. && circle.radius > 32. {
                    return Some((circle, shape.clip_rect));
                }
            }
            None
        })
        .expect("visible brush outline");
    let top = ring.center.y - ring.radius;
    assert!(top < photo.top() - 24.);
    assert!(clip.top() <= top, "brush outline clipped at the inset");
}
