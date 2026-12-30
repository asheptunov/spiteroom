//! Dialog surfaces shared by Import and Delete in the gallery.
use super::*;
use egui::{vec2, Color32, Context, Id, RichText, Stroke, Ui};

const RED: Color32 = Color32::from_rgb(255, 119, 118);

/// A dialog that warns, in red. Returns whether it was dismissed.
pub(crate) fn surface(ctx: &Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let fill = if v2::light(ctx) {
        Color32::from_rgb(255, 235, 237)
    } else {
        Color32::from_rgba_unmultiplied(51, 30, 34, 250)
    };
    panel(ctx, title, fill, RED, body)
}

/// The same dialog for a question where nothing can be lost.
pub(crate) fn choice(ctx: &Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let accent = ctx.global_style().visuals.text_color();
    panel(ctx, title, v2::glass_color(ctx, 250), accent, body)
}

fn panel(
    ctx: &Context,
    title: &str,
    fill: Color32,
    accent: Color32,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let gallery = v2::enabled(ctx);
    let mut frame = egui::Frame::window(&ctx.global_style()).inner_margin(20);
    let mut heading = RichText::new(title).heading();
    if gallery {
        frame = frame
            .corner_radius(22)
            .fill(fill)
            .stroke(Stroke::new(1.5, accent));
        heading = heading.strong().color(accent);
    }
    let key = Id::new(("dialog width", title));
    let width = ctx
        .data(|d| d.get_temp::<f32>(key))
        .unwrap_or(if title.starts_with("Delete") {
            520.
        } else {
            360.
        });
    let mut close = false;
    let modal = egui::Modal::new(Id::new("delete dialog"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(159))
        .show(ctx, |ui| {
            let available = ctx.content_rect().shrink(34.).size().max(vec2(180., 140.));
            ui.set_width(available.x.min(width));
            ui.horizontal(|ui| {
                ui.label(heading);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = v2::icon(ui, "Close dialog", "close").clicked();
                });
            });
            ui.add_space(9.);
            body(ui);
            if !gallery {
                return;
            }
            let grip = egui::Rect::from_center_size(
                ui.min_rect().right_bottom() + vec2(6., 6.),
                vec2(18., 18.),
            );
            let r = ui
                .interact(grip, key, egui::Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            for offset in [0., 5.] {
                ui.painter().line_segment(
                    [
                        grip.right_top() + vec2(0., offset),
                        grip.left_bottom() + vec2(offset, 0.),
                    ],
                    Stroke::new(1., accent),
                );
            }
            if r.dragged() {
                // Read pointer state before taking the context data lock.
                let delta = r.drag_delta().x;
                ctx.data_mut(|d| {
                    d.insert_temp(key, (width + 2. * delta).clamp(285., available.x.max(285.)))
                });
            }
        });
    if let Some(pointer) = ctx.pointer_hover_pos().filter(|_| gallery) {
        let mut shapes = Vec::new();
        v2_glass::rim(&mut shapes, modal.response.rect, pointer, 0.5);
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    close || modal.should_close()
}

/// What each delete choice does, and what can be recovered afterwards.
pub(crate) const DELETE_HELP: &str = concat!(
    "Both options remove the selected photos and their edits from this catalog. You can’t undo the removal in ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    ".\n\n\
    Select “Remove from Catalog” to keep the original files in place.\n\
    Select “Delete from Disk” to also move the originals to the Trash or Recycle Bin. You can restore the files until the Trash or Recycle Bin is emptied, which can happen automatically. You can’t restore the edits. \
    Files that other frames use and files on unavailable drives are skipped. On Windows, files that the Recycle Bin can’t hold are also skipped, such as those on network drives and memory cards."
);
pub(crate) fn cancel(ui: &mut Ui) -> bool {
    ui.button("Cancel").clicked()
}

pub(crate) fn delete(ctx: &Context, n: usize) -> Option<DeleteChoice> {
    let mut choice = None;
    let title = format!(
        "Delete {n} selected photo{}?",
        if n == 1 { "" } else { "s" }
    );
    let close = surface(ctx, &title, |ui| {
        egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 230.).max(68.))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.label(DELETE_HELP);
            });
        ui.add_space(14.);
        ui.horizontal_wrapped(|ui| {
            if cancel(ui) {
                choice = Some(DeleteChoice::Cancel);
            }
            if ui.button("Remove from Catalog").clicked() {
                choice = Some(DeleteChoice::CatalogOnly);
            }
            if crate::ui_originals::destructive(ui, "Delete from Disk") {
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
    fn gallery_import_closes_with_escape_and_back() {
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
        for lens in ["Selection", "Import options", "Confirm import"] {
            h.get_by_label(lens);
        }
        h.get_by_label("Folders").click();
        h.run_steps(8);
        h.get_by_label("Include subfolders");
        for _ in 0..2 {
            h.get_by_label("Group into shoots").click();
            h.run_steps(12);
            h.get_by_label("Selection");
        }
        h.get_by_label("Selection").click();
        h.run_steps(16);
        h.get_by_label("Group by");
        h.get_by_label("Keep open").click();
        h.run_steps(15);
        h.get_by_label("Folders").click();
        h.run_steps(16);
        h.get_by_label("Group into shoots").click();
        h.run_steps(16);
        h.get_by_label("Uncheck all").click();
        h.run_steps(5);
        h.get_by_label("Group by");
        h.get_by_label("Back").click();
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
        let key = Id::new(("dialog width", "Delete 2 selected photos?"));
        let grip = h.ctx.read_response(key).unwrap().rect.center();
        crate::smoke_helpers::drag_pointer(&mut h, grip, grip + vec2(25., 0.));
        assert!(h
            .ctx
            .data(|d| d.get_temp::<f32>(key))
            .is_some_and(|w| w > 520.));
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
