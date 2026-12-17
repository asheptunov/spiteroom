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
