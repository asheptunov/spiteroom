//! Which photo, frame, edit and destination each export job carries (#528).

use std::sync::Arc;

use super::*;

/// What the destination picker is being asked for.
pub(crate) enum Destination<'a> {
    File(&'a str),
    Folder,
}

impl RpeApp {
    /// The develop settings to export `id` with: the live in-editor edits for
    /// the photo they belong to (so a single export renders exactly what's on
    /// screen), otherwise the asset's saved settings (batch exports apply each
    /// photo's own recipe). The selection is not evidence of whose edits the
    /// editor holds.
    pub(crate) fn export_settings_for(&self, id: AssetId) -> Option<DevelopSettings> {
        if self.develop.working_id == Some(id) {
            Some(self.develop.working().clone())
        } else {
            self.asset(id).map(|a| a.develop.clone())
        }
    }

    /// One job per photo in `ids`. A single photo is saved as a chosen file,
    /// several land in a chosen folder as `<stem>.jpg`. Empty when the user
    /// cancels the picker or nothing resolves.
    pub(crate) fn export_jobs(
        &self,
        ids: &[AssetId],
        format: ExportFormat,
        pick: impl FnOnce(Destination<'_>) -> Option<PathBuf>,
    ) -> Vec<ExportJob> {
        // Hidden photos are still catalogued, so their files are protected too.
        let originals = Arc::new(export_publish::Originals::new(
            self.assets
                .iter()
                .chain(&self.hidden_assets)
                .map(|a| a.path.as_path()),
        ));
        let job = |id: AssetId, dest: PathBuf, replace: bool| {
            let asset = self.asset(id)?;
            Some(ExportJob {
                catalog: self.session.catalog.path().map(Path::to_owned),
                src: asset.path.clone(),
                frame: asset.frame_index,
                settings: self.export_settings_for(id)?,
                dest,
                replace,
                originals: originals.clone(),
                cancel: Default::default(),
            })
        };
        match ids {
            [] => Vec::new(),
            [only] => {
                let Some(name) = self
                    .asset(*only)
                    .map(|a| export_filename(&a.filename, format))
                else {
                    return Vec::new();
                };
                let Some(dest) = pick(Destination::File(&name)) else {
                    return Vec::new();
                };
                // The save dialog has already asked about an existing file.
                let replace = dest.exists();
                job(*only, dest, replace).into_iter().collect()
            }
            many => {
                let Some(dir) = pick(Destination::Folder) else {
                    return Vec::new();
                };
                let mut used = std::collections::HashSet::new();
                many.iter()
                    .filter_map(|&id| {
                        let name = export_filename(&self.asset(id)?.filename, format);
                        job(id, unique_export_path(&dir, &name, &mut used), false)
                    })
                    .collect()
            }
        }
    }

    /// Prompt for a destination and kick off a full-res export of `ids`.
    /// Returns whether a run was actually started.
    pub(crate) fn start_export(
        &mut self,
        ctx: &egui::Context,
        ids: &[AssetId],
        format: ExportFormat,
        profile: Option<ui_export_profile::Output>,
    ) -> bool {
        if self.overlays.rename.is_busy() {
            self.status = rename_flow::BUSY.into();
            return false;
        }
        self.commit_edit();
        let jobs = self.export_jobs(ids, format, |destination| match destination {
            Destination::File(name) => platform::pick_save_file(name),
            Destination::Folder => platform::pick_folder(),
        });
        if jobs.is_empty() {
            return false;
        }
        self.status = format!("exporting {} image(s)…", jobs.len());
        let gate = develop_preview::denoise_gate(self.preview_state.preview());
        self.export_flow
            .exporter
            .start(ctx, jobs, format, profile, gate);
        true
    }
}
