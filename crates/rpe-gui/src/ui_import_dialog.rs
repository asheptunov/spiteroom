//! Dialog surfaces shared by Import and Delete in the gallery.
use super::*;
use egui::{vec2, Color32, Context, Id, RichText, Stroke, Ui};

const RED: Color32 = Color32::from_rgb(255, 119, 118);

fn surface(ctx: &Context, title: &str, danger: bool, body: impl FnOnce(&mut Ui)) -> bool {
    let mut frame = egui::Frame::window(&ctx.global_style())
        .inner_margin(20)
        .corner_radius(22);
    if danger {
        frame = frame
            .fill(Color32::from_rgba_unmultiplied(51, 30, 34, 250))
            .stroke(Stroke::new(1.5, RED));
    }
    let mut close = false;
    let modal = egui::Modal::new(Id::new(("gallery dialog", danger)))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(if danger { 159 } else { 109 }))
        .show(ctx, |ui| {
            let available = ctx.content_rect().shrink(34.).size().max(vec2(180., 140.));
            if danger {
                ui.set_width(available.x.min(548.));
            } else {
                ui.set_width(available.x.min(1250.));
                ui.set_height(available.y.min(880.));
            }
            if !danger {
                crate::v2_glass::surface(ui, ui.max_rect().expand(19.), 22);
            }
            ui.horizontal(|ui| {
                let mut text = RichText::new(title).heading().strong();
                if danger {
                    text = text.color(RED);
                }
                ui.label(text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = v2::icon(
                        ui,
                        if danger {
                            "Close delete dialog"
                        } else {
                            "Close import"
                        },
                        "close",
                    )
                    .clicked();
                });
            });
            ui.add_space(9.);
            if danger {
                egui::ScrollArea::vertical()
                    .max_height((available.y - 56.).max(80.))
                    .show(ui, body);
            } else {
                body(ui);
            }
        });
    if let Some(pointer) = ctx.pointer_hover_pos() {
        let mut shapes = Vec::new();
        v2_glass::rim(
            &mut shapes,
            modal.response.rect,
            pointer,
            if danger { 0.5 } else { 1. },
        );
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    close || modal.should_close()
}

pub(super) fn import(ctx: &Context, body: impl FnOnce(&mut Ui)) -> bool {
    surface(ctx, "Import photos", false, body)
}

pub(super) fn cancel(ui: &mut Ui) -> bool {
    ui.add(egui::Button::new("Cancel").stroke(Stroke::new(1.2, RED)))
        .clicked()
}

pub(crate) fn delete(ctx: &Context, n: usize) -> Option<DeleteChoice> {
    let mut choice = None;
    let title = format!(
        "Delete {n} selected photo{}?",
        if n == 1 { "" } else { "s" }
    );
    let close = surface(ctx, &title, true, |ui| {
        ui.label(
            RichText::new(
                "Both options remove the selected photos and their edits from this catalog.",
            )
            .strong(),
        );
        ui.add_space(5.);
        ui.label("Remove from Catalog keeps the original files in place.");
        ui.label("Delete from Disk moves the originals to the Trash or Recycle Bin. It skips unavailable drives and keeps shared files until the last frame is removed.");
        ui.add_space(14.);
        ui.horizontal_wrapped(|ui| {
            if cancel(ui) {
                choice = Some(DeleteChoice::Cancel);
            }
            if ui.button("Remove from Catalog").clicked() {
                choice = Some(DeleteChoice::CatalogOnly);
            }
            let destructive = egui::Button::new(
                RichText::new("Delete from Disk")
                    .color(Color32::WHITE)
                    .strong(),
            )
            .fill(Color32::from_rgb(181, 38, 53))
            .stroke(Stroke::new(1., RED));
            if ui.add(destructive).clicked() {
                choice = Some(DeleteChoice::Disk);
            }
        });
    });
    if close {
        Some(DeleteChoice::Cancel)
    } else {
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn gallery_import_closes_with_escape_and_corner_button() {
        let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
        app.open_import_overlay();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if !v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), true);
                }
                app.import_overlay_ui(ui.ctx());
            },
            app,
        );
        h.set_size(vec2(1060., 670.));
        h.run_steps(10);
        h.get_by_label("Close import").click();
        h.run_steps(3);
        assert!(h.state().import_flow.overlay.is_none());
        h.state_mut().open_import_overlay();
        h.run_steps(10);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.state().import_flow.overlay.is_none());
    }

    #[test]
    fn gallery_delete_cancel_and_catalog_only() {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
        app.open_delete_prompt_for(ids.clone());
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if !v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), true);
                }
                app.delete_overlay_ui(ui.ctx());
            },
            app,
        );
        h.set_size(vec2(840., 540.));
        h.run_steps(10);
        h.get_by_label("Delete from Disk");
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(h.state().overlays.delete_prompt.is_none());
        assert_eq!(h.state().assets.len(), 2);
        h.state_mut().open_delete_prompt_for(vec![ids[0]]);
        h.run_steps(10);
        h.get_by_label("Remove from Catalog").click();
        h.run_steps(3);
        assert!(h.state().asset(ids[0]).is_none());
        assert!(h.state().asset(ids[1]).is_some());
    }
}
