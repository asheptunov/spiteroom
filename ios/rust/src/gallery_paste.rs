use super::*;
use egui::Button;

impl EmptyApp {
    fn paste_result(&self, count: usize, failures: &[(AssetId, String)]) -> String {
        let mut message = format!("Updated {count} photos.");
        for (id, error) in failures {
            let name = self
                .assets
                .iter()
                .find(|photo| photo.id == *id)
                .map(|photo| photo.filename.as_str())
                .unwrap_or("Unavailable photo");
            message.push_str(&format!("\n{name}: {error}"));
        }
        message
    }

    pub(super) fn paste_controls(&mut self, ui: &mut egui::Ui) {
        let Some(catalog) = self.catalog.as_ref().map(Rc::clone) else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if self.selection.active() {
                let ready = self.selection.len() != 0 && edit_clipboard::ready(ui.ctx());
                if ui.add_enabled(ready, Button::new("Paste edits…")).clicked() {
                    self.paste_pending = true;
                }
            }
            for undo in [true, false] {
                let available = self.paste_history.iter().any(|edit| edit.undone != undo);
                if available
                    && ui
                        .button(if undo { "Undo paste" } else { "Redo paste" })
                        .clicked()
                {
                    let failures = edit_clipboard::replay(&catalog, &mut self.paste_history, undo);
                    for edit in &self.paste_history {
                        self.thumbs.invalidate(edit.asset);
                    }
                    self.error = (!failures.is_empty()).then(|| self.paste_result(0, &failures));
                    self.refresh_assets();
                }
            }
        });
        if !self.paste_pending {
            return;
        }
        let modal = egui::Modal::new(egui::Id::new("paste selection")).show(ui.ctx(), |ui| {
            ui.heading(format!("Paste edits to {} photos?", self.selection.len()));
            ui.label("Apply the copied settings to each photo’s selected version.");
            ui.horizontal(|ui| {
                (
                    ui.button("Cancel").clicked(),
                    ui.button("Paste edits").clicked(),
                )
            })
            .inner
        });
        if modal.inner.1 {
            self.paste_pending = false;
            if let Some(recipe) = edit_clipboard::recipe(ui.ctx()) {
                let mut targets: Vec<_> = self.selection.ids().copied().collect();
                targets.sort_unstable();
                let result = edit_clipboard::paste_many(&catalog, &recipe, targets, |id, next| {
                    let asset = self
                        .assets
                        .iter()
                        .find(|photo| photo.id == id)
                        .ok_or("Photo is unavailable.")?;
                    let source = CatalogPhoto::new(&catalog, asset.clone(), &self.registry)?;
                    edit_clipboard::validate_profile(Some(&source), next)
                });
                let count = result.edits.len();
                for edit in &result.edits {
                    self.thumbs.invalidate(edit.asset);
                }
                if count != 0 {
                    self.paste_history = result.edits;
                }
                self.error = Some(self.paste_result(count, &result.failures));
                self.refresh_assets();
            }
        } else if modal.inner.0 || modal.should_close() {
            self.paste_pending = false;
        }
    }
}
