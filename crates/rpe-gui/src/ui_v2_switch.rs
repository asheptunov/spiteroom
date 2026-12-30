//! Switching a photo or the catalog to V2, and showing the result.
use crate::RpeApp;
use rpe_catalog::{
    compatibility::needs_process_upgrade,
    v2_choice::{self, Switched},
    Result,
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
    let Some(id) = app.develop.working_id else {
        return Ok(());
    };
    match v2_choice::switch(&app.session.catalog, id)? {
        Switched::InPlace(entry) => {
            app.accept_saved_edit(entry);
            app.status = format!("Switched 1 photo to V2. {FEEDBACK}");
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
    Ok(())
}

/// Use V2 for the catalog and, with `and_photo`, for the open photo.
pub(super) fn catalog(app: &mut RpeApp, and_photo: bool) -> Result<()> {
    app.commit_edit();
    let switched = v2_choice::turn_on(&app.session.catalog)?;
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
    let done = format!("Switched {switched} {photos} to V2. {FEEDBACK}");
    if and_photo && super::target(app).is_some() {
        if let Err(error) = photo(app) {
            app.status = format!("{done} Couldn’t switch this photo. {error}");
        }
        return Ok(());
    }
    app.status = done;
    Ok(())
}
