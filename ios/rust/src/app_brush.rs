use super::PreviewApp;
use eframe::egui::{self, Color32, Rect};

impl PreviewApp {
    pub(super) fn brush_overlay(&mut self, ui: &egui::Ui, area: Rect, ready: bool) {
        let events = self.photo.take_tool_events();
        if !ready {
            self.masking.cancel_brush();
            self.masking.cancel_shape();
            return;
        }
        let (Some(image), Some(shown)) = (self.photo.image_rect(area, ui.ctx()), self.shown) else {
            self.masking.cancel_brush();
            self.masking.cancel_shape();
            return;
        };
        let had_events = !events.is_empty();
        let changed = if self.masking.shape_active() {
            self.masking
                .shape_events(&mut self.edits, image, shown.oriented_size, events)
        } else {
            self.masking
                .brush_events(&mut self.edits, image, shown.oriented_size, events)
        };
        if changed || self.edits.save_failed() {
            self.submit(true);
        }
        if had_events {
            ui.ctx().request_repaint();
        }
        if let Some(texture) = self.photo.source.and_then(|source| {
            self.masking.texture(
                ui.ctx(),
                self.edits.working(),
                source,
                shown.oriented_size,
                shown.id,
                self.latest_id,
            )
        }) {
            ui.painter().with_clip_rect(area).image(
                texture.id(),
                image,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        if self.masking.shape_active() {
            self.masking
                .shape_handles(ui, area, image, self.edits.working(), shown.oriented_size);
        } else {
            self.masking.brush_cursor(ui, area, image);
        }
    }
}
