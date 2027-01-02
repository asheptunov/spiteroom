use std::rc::Rc;

use rpe_catalog::{AssetId, PhotoSummary};

use super::{CatalogPhoto, EmptyApp};
use crate::app::{edit_history::EditHistory, PreviewApp};

impl EmptyApp {
    fn prepare_photo(&self, id: AssetId) -> Result<PreviewApp, String> {
        let catalog = self
            .catalog
            .as_ref()
            .map(Rc::clone)
            .ok_or("Photo library is unavailable.")?;
        let asset = catalog
            .get(id)
            .map_err(|error| error.to_string())?
            .ok_or("Photo is unavailable.")?;
        let photo = CatalogPhoto::new(&catalog, PhotoSummary::from(&asset), &self.registry)?;
        let edits = EditHistory::from_catalog(Rc::clone(&catalog), &asset)
            .map_err(|error| error.to_string())?;
        let mut preview = PreviewApp::from_source(photo, edits);
        preview.info =
            super::super::photo_info::InfoDialog::new(catalog, &asset, preview.filename.clone());
        Ok(preview)
    }

    pub(super) fn open_photo(&mut self, id: AssetId) {
        // Prepare the new durable recipe before releasing the current photo.
        // A catalog read failure leaves the current editor and worker usable.
        let mut next = match self.prepare_photo(id) {
            Ok(preview) => preview,
            Err(error) => {
                if let Some(preview) = &mut self.preview {
                    preview.error = Some(error);
                } else {
                    self.error = Some(error);
                }
                return;
            }
        };
        next.back_to_compare = matches!(
            self.inspection,
            Some(super::inspection::Inspection::Compare(_))
        );
        if !self.commit_current_photo() {
            return;
        }
        if let Some(previous) = &mut self.preview {
            // Navigation preserves how the photographer is inspecting photos.
            // Gesture ownership, edit history and render requests belong to
            // the individual photo and start fresh.
            next.panel = previous.panel;
            next.lens = previous.lens;
            next.before = previous.before;
            next.photo.viewport = std::mem::take(&mut previous.photo.viewport);
            next.canvas_id = previous.canvas_id;
            next.canvas_surface = previous.canvas_surface;
        }
        self.retire_current_photo();
        if let Some(super::inspection::Inspection::Compare(pair)) = &mut self.inspection {
            pair.select(id);
        }
        next.scopes.restore_options(self.scope_options);
        next.proof.choice = std::mem::take(&mut self.proof_choice);
        self.preview = Some(next);
        crate::files::set_drop_enabled(false);
    }

    pub(super) fn close_photo(&mut self) {
        if self.commit_current_photo() {
            self.retire_current_photo();
        }
    }

    fn commit_current_photo(&mut self) -> bool {
        let Some(preview) = &mut self.preview else {
            return true;
        };
        preview.masking.cancel(preview.worker.as_ref());
        preview.masking.finish(&mut preview.edits);
        if preview.edits.commit() {
            return true;
        }
        // A failed commit rolls the working recipe back; make that rollback
        // visible and leave the editor open with its save error.
        preview.active_control = None;
        preview.submit(true);
        false
    }

    fn retire_current_photo(&mut self) {
        let Some(mut preview) = self.preview.take() else {
            return;
        };
        self.scope_options = preview.scopes.options();
        self.proof_choice = preview.proof.choice.clone();
        if let Some(source) = &preview.source {
            self.thumbs.invalidate(source.asset.id);
            self.inspection_thumbs.invalidate(source.asset.id);
        }
        if let Some(error) = preview.edits.error() {
            self.error = Some(error.into());
        }
        if let Some(worker) = preview.worker.take() {
            worker.shutdown();
            self.retiring = Some(worker);
        }
        self.browse.invalidate();
        self.refresh_assets();
    }
}
