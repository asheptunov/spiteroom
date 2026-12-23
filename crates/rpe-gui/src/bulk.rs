//! Library changes to many photos, saved together (#529). One save per photo
//! froze the window for 26 seconds when all of a 10,000-photo catalog was rated.

use super::*;
use rpe_catalog::batch;

/// Run `change` and save everything it wrote at once. If that fails, nothing is
/// kept: the photos are reloaded, the status says why, and this returns `false`.
pub(crate) fn save(app: &mut RpeApp, change: impl FnOnce(&mut RpeApp)) -> bool {
    if let Err(e) = batch::begin(&app.session.catalog) {
        app.status = failed(&e);
        return false;
    }
    change(app);
    if let Err(e) = batch::commit(&app.session.catalog) {
        app.reload_assets();
        app.status = failed(&e);
        return false;
    }
    true
}

fn failed(error: &rpe_catalog::CatalogError) -> String {
    format!("Couldn\u{2019}t save the change. No photos were updated. {error}")
}

#[cfg(test)]
#[path = "bulk_tests.rs"]
mod tests;
