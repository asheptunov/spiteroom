use std::rc::Rc;

use rpe_catalog::{AssetId, PhotoSummary};

use super::{CatalogPhoto, EmptyApp};
use crate::app::{edit_history::EditHistory, pending_edit::Leave, PreviewApp};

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
        if self.recovery_conflict.is_some()
            || self.recovery_read.is_some()
            || crate::pending_journal::clearing()
        {
            return;
        }
        if let Some(preview) = &mut self.preview {
            if !preview.request_leave(Leave::Photo(id)) {
                return;
            }
        }
        self.open_resolved_photo(id);
    }

    fn open_resolved_photo(&mut self, id: AssetId) {
        // Prepare the new durable recipe before releasing the current photo.
        // A catalog read failure leaves the current editor and worker usable.
        let mut next = match self.prepare_photo(id) {
            Ok(preview) => preview,
            Err(error) => {
                if let Some(preview) = &mut self.preview {
                    if preview.panel == crate::app::PanelMode::Masking {
                        preview.mask_entry = Some(preview.edits.working().clone());
                    }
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
            if next.panel == crate::app::PanelMode::Masking {
                next.mask_entry = Some(next.edits.working().clone());
            }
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
        next.proof = std::mem::take(&mut self.proof_session);
        self.preview = Some(next);
        crate::files::set_drop_enabled(false);
    }

    pub(super) fn close_photo(&mut self) {
        if let Some(preview) = &mut self.preview {
            if !preview.request_leave(Leave::Gallery) {
                return;
            }
        }
        self.close_resolved_photo();
    }

    fn close_resolved_photo(&mut self) {
        if self.commit_current_photo() {
            self.retire_current_photo();
        }
    }

    pub(super) fn take_resolved_leave(&mut self) -> bool {
        if crate::pending_journal::clearing() {
            return false;
        }
        let Some(action) = self
            .preview
            .as_mut()
            .and_then(|preview| preview.ready_leave.take())
        else {
            return false;
        };
        match action {
            Leave::Gallery => self.close_resolved_photo(),
            Leave::Photo(id) => self.open_resolved_photo(id),
            Leave::Invalidated { catalog_changed } => self.retire_invalidated(catalog_changed),
        }
        true
    }

    fn retire_invalidated(&mut self, catalog_changed: bool) {
        self.inspection = None;
        self.info = Default::default();
        self.selection.done();
        self.paste_history.clear();
        self.thumbs.reset();
        self.inspection_thumbs.reset();
        if catalog_changed {
            self.catalog = None;
            self.registry_path = None;
            self.assets.clear();
            self.scope_assets = 0;
            self.unresolved_legacy.clear();
        } else if let Some(catalog) = &self.catalog {
            if let Err(error) = self.organization.reload(catalog) {
                crate::log(&format!(
                    "[ipad] refresh after invalidated photo failed: {error}"
                ));
            }
        }
        // The old preview must never commit against a replacement row or file.
        self.retire_current_photo();
        self.error = Some(if catalog_changed {
            "The photo library changed. Reopen Spiteroom to continue editing.".into()
        } else {
            "The original photo changed. Select a photo to open its current edits.".into()
        });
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
        // Keep the failed intent and editor open until the user resolves it.
        preview.active_control = None;
        preview.submit(true);
        preview.publish_edit();
        false
    }

    fn retire_current_photo(&mut self) {
        let Some(mut preview) = self.preview.take() else {
            return;
        };
        self.scope_options = preview.scopes.options();
        self.proof_session = preview.proof.take_session();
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

impl EmptyApp {
    pub(super) fn recover_edit(&mut self) {
        let Some(path) = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.path().map(crate::pending_journal::path))
        else {
            return;
        };
        self.recovery_conflict = None;
        self.recovery_read = Some((path.clone(), crate::pending_journal::read_async(path)));
    }

    pub(super) fn poll_recovery(&mut self) {
        let Some((path, receive)) = &self.recovery_read else {
            return;
        };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Recovery storage unavailable.".into()),
        };
        let path = path.clone();
        self.recovery_read = None;
        let result = (|| -> Result<(), String> {
            let Some(candidate) = result? else {
                return Ok(());
            };
            let mut preview = self.prepare_photo(candidate.identity.asset())?;
            if preview.edits.recover(&candidate)? {
                crate::pending_journal::adopt(path.clone(), &candidate);
                // A failed catalog preflight can return to edit recovery in
                // a running Gallery session, including its selected proof.
                preview.proof = std::mem::take(&mut self.proof_session);
                preview.publish_edit();
                self.preview = Some(preview);
            } else {
                crate::pending_journal::start_clear(path.clone(), true);
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.recovery_conflict = Some((path, error));
        }
    }
}
