//! Crop-mode entry, rendering and controls for the tablet Develop app.

use super::{
    crop_edit::CropEdit,
    crop_ui,
    tablet::{self, LightPanel},
    viewport::Zoom,
    PreviewApp,
};
use eframe::egui;

impl PreviewApp {
    pub(super) fn enter_crop(&mut self) {
        if self.masking.has_draft() || !self.edits.commit() {
            return;
        }
        self.active_control = None;
        self.before = false;
        self.benchmark = None;
        self.subject_benchmark = None;
        if self.panel == super::PanelMode::Masking {
            self.masking.cancel(self.worker.as_ref());
            self.masking.finish(&mut self.edits);
        }
        self.mask_entry = None;
        self.panel = super::PanelMode::Crop;
        self.crop_edit = Some(CropEdit::new(&mut self.edits));
        self.photo.select_zoom(Zoom::Fit);
        self.submit(true);
    }

    pub(super) fn finish_crop(&mut self, cancel: bool) {
        let Some(crop) = self.crop_edit.as_mut() else {
            return;
        };
        if cancel {
            crop.cancel_drag(&mut self.edits);
        } else {
            crop.finish_drag(&mut self.edits);
        }
        crop.finish_angle(&mut self.edits);
        if cancel && !crop.cancel(&mut self.edits) {
            return;
        }
        if !self.edits.commit() {
            return;
        }
        self.crop_edit = None;
        self.panel = super::PanelMode::Adjust;
        self.photo.crop_preview = false;
        self.photo.select_zoom(Zoom::Fit);
        self.submit(true);
    }

    pub(super) fn crop_keyboard(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        map: &super::keyboard::Bindings,
    ) -> bool {
        let Some(command) = self
            .photo
            .source
            .is_some()
            .then(|| crop_ui::keyboard(ctx, self.canvas_id, raw, self.crop_edit.is_some(), map))
            .flatten()
        else {
            return false;
        };
        use crop_ui::KeyCommand;
        match command {
            KeyCommand::Enter => self.enter_crop(),
            KeyCommand::Apply => self.finish_crop(false),
            KeyCommand::Cancel => self.finish_crop(true),
            KeyCommand::Flip | KeyCommand::Undo | KeyCommand::Redo
                if self.settled_edit().is_some() =>
            {
                if let Some(edit) = &mut self.crop_edit {
                    if command == KeyCommand::Flip {
                        let aspect = self.photo.source.map_or(1.0, |[w, h]| w as f32 / h as f32);
                        edit.flip_ratio(&mut self.edits, aspect);
                    } else if edit.undo(&mut self.edits, command == KeyCommand::Redo) {
                        self.submit(true);
                    }
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn crop_overlay(&mut self, ui: &egui::Ui, area: egui::Rect, ready: bool) {
        let events = self.photo.take_tool_events();
        if ready {
            if let (Some(edit), Some(image)) =
                (&mut self.crop_edit, self.photo.image_rect(area, ui.ctx()))
            {
                if !events.is_empty() {
                    for event in events {
                        if self.edits.save_failed() {
                            break;
                        }
                        edit.pointer(&mut self.edits, image, event);
                    }
                    ui.ctx().request_repaint();
                }
                let crop = CropEdit::crop(&self.edits);
                self.photo.paint_crop(ui, area, image, crop);
                crop_ui::paint_overlay(ui.painter(), area, image, edit, crop);
            }
        } else if self.error.is_none() {
            tablet::preparing_crop(ui, area);
        }
    }

    pub(super) fn crop_panel(&mut self, ui: &mut egui::Ui, panel: LightPanel, ready: bool) {
        let Some(edit) = &mut self.crop_edit else {
            return;
        };
        let aspect = self.photo.source.map_or(1.0, |[w, h]| w as f32 / h as f32);
        match panel.show_crop(ui, edit, &mut self.edits, aspect, ready) {
            crop_ui::Command::Render => self.submit(true),
            crop_ui::Command::Apply => self.finish_crop(false),
            crop_ui::Command::Cancel => self.finish_crop(true),
            crop_ui::Command::Continue => {}
        }
    }
}
