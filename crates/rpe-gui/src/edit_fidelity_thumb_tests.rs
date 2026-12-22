//! #528: a photo marked Edited must never be represented by the camera image.

use crate::smoke_helpers::app_with_photos;
use crate::thumbs::ThumbKey;
use crate::ui_versions::thumbs::{intercept, Size, Source};
use crate::{DevelopSettings, RpeApp};

/// An app whose first photo is edited, has an unreadable original (so the
/// edited thumbnail cannot be rendered) and has a camera thumbnail cached.
fn edited_with_camera_thumb() -> (RpeApp, egui::Context, egui::TextureId) {
    let (mut app, ids) = app_with_photos(1);
    let edit = DevelopSettings {
        exposure: 1.5,
        ..Default::default()
    };
    app.session.catalog.update_develop(ids[0], &edit).unwrap();
    app.reload_assets();
    app.develop.working_id = None;
    let ctx = egui::Context::default();
    let camera = ctx.load_texture(
        "camera image",
        egui::ColorImage::filled([8, 6], egui::Color32::GREEN),
        Default::default(),
    );
    let id = camera.id();
    let path = app.asset(ids[0]).unwrap().path.clone();
    app.thumbs
        .insert_for_test(ThumbKey::Asset(ids[0], path), Some(camera));
    (app, ctx, id)
}

fn paints(shape: &egui::Shape, texture: egui::TextureId) -> bool {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().any(|s| paints(s, texture)),
        egui::Shape::Mesh(mesh) => mesh.texture_id == texture,
        egui::Shape::Rect(rect) => rect
            .brush
            .as_ref()
            .is_some_and(|b| b.fill_texture_id == texture),
        _ => false,
    }
}

/// Run `body` through the loading frames and the frames after its render
/// fails, and report whether any of them painted `camera`.
fn ever_paints(
    app: RpeApp,
    ctx: egui::Context,
    camera: egui::TextureId,
    body: impl Fn(&mut RpeApp, &mut egui::Ui) + 'static,
) -> bool {
    let jobs = intercept(&ctx, Size::Tile as usize);
    let mut app = app;
    let (mut painted, mut failed) = (false, 0);
    for _ in 0..4 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 720.),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| body(&mut app, ui));
        painted |= output.shapes.iter().any(|s| paints(&s.shape, camera));
        for job in jobs.try_iter() {
            let image = job.render(&mut Source::default());
            assert!(image.is_none(), "the original does not exist");
            job.finish(image);
            failed += 1;
        }
    }
    assert_eq!(failed, 1, "the edited render was asked for and failed");
    painted
}

#[test]
fn a_failed_edited_thumbnail_never_falls_back_to_the_camera_image_in_new_ui() {
    let (app, ctx, camera) = edited_with_camera_thumb();
    assert!(!ever_paints(app, ctx, camera, |app, ui| {
        crate::v2_library::filmstrip_for_test(app, ui)
    }));
}

#[test]
fn classic_grid_never_shows_the_camera_image_for_an_edited_photo() {
    let (app, ctx, camera) = edited_with_camera_thumb();
    let id = app.assets.as_slice()[0].id;
    assert!(!ever_paints(app, ctx, camera, move |app, ui| {
        app.thumb_cell(ui, id, false);
    }));
}

#[test]
fn classic_filmstrip_never_shows_the_camera_image_for_an_edited_photo() {
    let (app, ctx, camera) = edited_with_camera_thumb();
    assert!(!ever_paints(app, ctx, camera, |app, ui| app.filmstrip(ui)));
}
