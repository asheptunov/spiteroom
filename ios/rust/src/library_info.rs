//! Inspect one selected photo without opening or decoding its original.
use eframe::egui;
use std::rc::Rc;

use super::{catalog_session, EmptyApp};
use crate::app::photo_info::InfoDialog;

impl EmptyApp {
    pub(super) fn info_controls(&mut self, ui: &mut egui::Ui) {
        if self.selection.len() != 1 {
            return;
        }
        if ui
            .add_sized([72.0, 44.0], egui::Button::new("Info"))
            .clicked()
        {
            let result = (|| {
                let id = *self.selection.ids().next().ok_or("Select a photo")?;
                let catalog = self
                    .catalog
                    .as_ref()
                    .map(Rc::clone)
                    .ok_or("Photo library is unavailable.")?;
                let asset = catalog
                    .get(id)
                    .map_err(|error| error.to_string())?
                    .ok_or("Photo is unavailable.")?;
                let filename = catalog_session::source_display_name(
                    &self.registry,
                    &rpe_catalog::PhotoSummary::from(&asset),
                );
                let mut info = InfoDialog::new(catalog, &asset, filename);
                info.open();
                Ok::<_, String>(info)
            })();
            match result {
                Ok(info) => self.info = info,
                Err(error) => self.error = Some(error),
            }
        }
    }
}
