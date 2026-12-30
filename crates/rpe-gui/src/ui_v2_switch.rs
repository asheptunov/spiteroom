//! Switching a photo or the catalog to V2, and showing the result.
use super::upgrade::Done;
use crate::RpeApp;
use rpe_catalog::{
    compatibility::needs_process_upgrade,
    v2_choice::{self, Switched},
    AssetId, Result,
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
    match done {
        Done::Catalog {
            switched,
            and_photo,
        } => show_catalog(app, switched, and_photo),
        Done::Photo(id, switched) if app.develop.working_id == Some(id) => {
            show_photo(app, id, switched);
        }
        // An agent opened another photo in the meantime.
        Done::Photo(..) => app.reload_assets(),
    }
}

fn show_photo(app: &mut RpeApp, id: AssetId, switched: Switched) {
    match switched {
        Switched::InPlace(entry) => {
            app.accept_saved_edit(entry);
            app.status = format!("Upgraded 1 photo to V2. {FEEDBACK}");
        }
        Switched::NewVersion(version) => {
            let name = version.name.clone();
            app.finish_version_change(id, version);
            app.status = format!("Added version \"{name}\". Find the earlier one in Versions.");
        }
        Switched::Already => {
            app.status = "This photo already uses V2. Reopen it to refresh the preview.".into();
        }
    }
}

fn show_catalog(app: &mut RpeApp, switched: usize, and_photo: bool) {
    let open = app.develop.working_id;
    let version = open.and_then(|id| app.session.catalog.active_develop_version(id).ok());
    match (open, version) {
        // The editor would otherwise save its old settings over the new ones.
        (Some(id), Some(version)) if &version.develop != app.develop.working() => {
            app.finish_version_change(id, version);
        }
        _ => app.reload_assets(),
    }
    let photos = if switched == 1 { "photo" } else { "photos" };
    let done = format!("Upgraded {switched} {photos} to V2. {FEEDBACK}");
    if and_photo && super::target(app).is_some() {
        if let Err(error) = photo(app) {
            app.status = format!("{done} Couldn’t upgrade this photo. {error}");
        }
        return;
    }
    app.status = done;
}
