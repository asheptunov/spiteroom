//! Switching a photo or the catalog to V2, and showing the result.
use super::upgrade::Done;
use crate::RpeApp;
use rpe_catalog::{
    compatibility::needs_process_upgrade,
    v2_choice::{self, Switched},
    AssetId, DevelopVersion, Result,
};

/// Short enough for the Classic UI status line at the default window size.
const FEEDBACK: &str = "To report a problem, use File > Send Feedback.";

pub(super) fn chosen(app: &RpeApp) -> bool {
    matches!(v2_choice::read(&app.session.catalog), Ok(Some(true)))
}

/// Whether V2 needs no more questions in this catalog.
pub(super) fn agreed(app: &RpeApp) -> bool {
    chosen(app) && !needs_process_upgrade(&app.session.catalog).unwrap_or(true)
}

/// Switch the open photo. Edits stay in their version, beside a new one.
pub(super) fn photo(app: &mut RpeApp) -> Result<()> {
    if let Some(id) = app.develop.working_id {
        let switched = v2_choice::switch(&app.session.catalog, id)?;
        show_photo(app, id, switched);
    }
    Ok(())
}

/// Show what an upgrade changed in the catalog.
pub(super) fn finish(app: &mut RpeApp, done: Done) {
    app.show_assets(done.assets);
    let open = app.develop.working_id;
    let mut said = None;
    if let Some(switched) = done.catalog {
        let photos = if switched == 1 { "photo" } else { "photos" };
        said = Some(format!("Upgraded {switched} {photos} to V2. {FEEDBACK}"));
    }
    match done.photo {
        Some((id, Ok(Switched::InPlace(entry)))) if open == Some(id) => {
            app.accept_saved_edit(entry);
            said.get_or_insert(format!("Upgraded 1 photo to V2. {FEEDBACK}"));
        }
        Some((_, Ok(Switched::NewVersion(version)))) => said = Some(added(&version)),
        Some((_, Err(error))) => {
            let done = said.unwrap_or_default();
            said = Some(format!("{done} Couldn’t upgrade this photo. {error}"));
        }
        _ => {}
    }
    // The editor would otherwise save its old settings over the new ones.
    let version = open.and_then(|id| app.session.catalog.active_develop_version(id).ok());
    if let (Some(id), Some(version)) = (open, version) {
        let same = app.develop.working_version == Some(version.id);
        if !same || &version.develop != app.develop.working() {
            app.open_version(id, version);
        }
    }
    if let Some(said) = said {
        app.status = said;
    }
}

fn added(version: &DevelopVersion) -> String {
    let name = &version.name;
    format!("Added version \"{name}\". Find the earlier one in Versions.")
}

fn show_photo(app: &mut RpeApp, id: AssetId, switched: Switched) {
    match switched {
        Switched::InPlace(entry) => {
            app.accept_saved_edit(entry);
            app.status = format!("Upgraded 1 photo to V2. {FEEDBACK}");
        }
        Switched::NewVersion(version) => {
            let said = added(&version);
            app.finish_version_change(id, version);
            app.status = said;
        }
        Switched::Already => {
            app.status = "This photo already uses V2. Reopen it to refresh the preview.".into();
        }
    }
}
