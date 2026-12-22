//! Startup resolution and catalog transitions, outside the frame renderer.
use super::*;
#[path = "catalog_schedule.rs"]
pub(crate) mod schedule;
use catalog_flow::{CatalogPreferences, CatalogRequest};

pub(crate) fn startup(
    explicit: Option<PathBuf>,
    default: PathBuf,
    prefs: &CatalogPreferences,
) -> (PathBuf, bool) {
    if let Some(path) = explicit {
        return (path, true);
    }
    if let Some(path) = prefs.recent.first() {
        return (path.clone(), false);
    }
    let create = !default.exists();
    (default, create)
}

pub(crate) fn open_path(path: &Path, create: bool) -> Result<(Catalog, OpenReport), String> {
    let path = catalog_flow::absolute(path)?;
    if create && !path.exists() {
        ensure_catalog_parent(&path).map_err(|e| e.to_string())?;
        Catalog::open_with_report(&path).map_err(|e| e.to_string())
    } else {
        rpe_catalog::management::open_scheduled(&path, schedule::backup(&path))
            .map_err(|e| e.to_string())
    }
}

pub(crate) fn remember(app: &mut RpeApp) {
    if let Some(path) = app.session.catalog.path().map(Path::to_path_buf) {
        logging::log_line(format!("opened catalog: {}", path.display()));
        schedule::deep(app, &path);
        if let Err(e) = app
            .catalog_flow
            .preferences
            .remember(path, app.catalog_flow.preferences_path.as_deref())
        {
            app.status = format!("Catalog opened, but startup preference couldn't be saved: {e}");
        }
    }
}

pub(crate) fn is_current(app: &RpeApp, path: &Path) -> bool {
    let Some(current) = app.session.catalog.path() else {
        return false;
    };
    match (fs::canonicalize(current), fs::canonicalize(path)) {
        (Ok(current), Ok(candidate)) => current == candidate,
        _ => false,
    }
}

pub(crate) fn process_request(state: &mut RpeAppState) {
    let RpeAppState::Open(app) = state else {
        return;
    };
    if !app.catalog_flow.approved {
        return;
    }
    app.catalog_flow.approved = false;
    let Some(request) = app.catalog_flow.request.take() else {
        return;
    };
    if let CatalogRequest::Open(path) = &request {
        if is_current(app, path) {
            return;
        }
    }
    let candidate = match &request {
        CatalogRequest::Open(path) => Some(path),
        CatalogRequest::Restore(backup) => Some(&backup.path),
        CatalogRequest::New(_) => None,
    };
    if let Some(notice) = candidate.and_then(|path| crate::catalog_upgrade::Notice::inspect(path)) {
        app.catalog_flow.upgrade = Some(notice);
        return;
    }
    if let Err(error) = catalog_flow::prepare_switch(app) {
        app.status = error;
        return;
    }
    let settings_path = app.settings_flow.settings_path.clone();
    let denoise_gate = develop_preview::denoise_gate(app.preview_state.preview());
    let is_new = matches!(request, CatalogRequest::New(_));
    match request {
        CatalogRequest::Open(path) | CatalogRequest::New(path) => {
            // New uses exclusive file creation; Open never creates a missing file.
            let result = if is_new {
                catalog_flow::absolute(&path).and_then(|p| {
                    rpe_catalog::management::create_catalog(&p).map_err(|e| e.to_string())
                })
            } else {
                open_path(&path, false)
            };
            match result {
                Ok((catalog, report)) => {
                    let mut next = RpeApp::new_with_settings_path(catalog, settings_path)
                        .enable_panic_recovery();
                    reuse_denoise_gate(&mut next, denoise_gate);
                    if report.migrated_from.is_some() {
                        next.status =
                            "Catalog upgraded; its previous database was backed up.".into();
                    }
                    rename_flow::recovered(&mut next, report.renames);
                    remember(&mut next);
                    if next.catalog_flow.saved_library.is_empty() {
                        next.settings_flow.settings.collapsed_folders.clear();
                    }
                    std::mem::swap(&mut next.update_flow, &mut app.update_flow);
                    std::mem::swap(&mut next.support_flow, &mut app.support_flow);
                    next.debug_overlay = app.debug_overlay;
                    **app = next;
                }
                Err(e) => app.status = format!("Couldn't open {}: {e}", path.display()),
            }
        }
        CatalogRequest::Restore(backup) => {
            let Some(path) = app.session.catalog.path().map(Path::to_path_buf) else {
                return;
            };
            if let Err(e) = rpe_catalog::management::validate(&backup.path) {
                app.status = format!("Backup is not usable: {e}");
                return;
            }
            let safety = match app.session.catalog.backup(BackupReason::Manual) {
                Ok(info) => info,
                Err(e) => {
                    app.status = format!("Couldn't preserve the current catalog: {e}");
                    return;
                }
            };
            // Drop the entire app, including its SQLite connection and worker receivers,
            // before replacing any files (required by Windows file locking).
            *state = RpeAppState::Recovery(Box::new(RecoveryScreen::new(
                path.clone(),
                "Restoring catalog".into(),
            )));
            match restore_and_reopen(&path, &backup.path) {
                Ok(catalog) => {
                    let mut next = RpeApp::new_with_settings_path(catalog, settings_path)
                        .enable_panic_recovery();
                    reuse_denoise_gate(&mut next, denoise_gate);
                    next.status = format!(
                        "Catalog restored. Previous contents preserved at {}",
                        safety.path.display()
                    );
                    rename_flow::check(&mut next);
                    remember(&mut next);
                    *state = RpeAppState::Open(Box::new(next));
                }
                Err(e) => match restore_and_reopen(&path, &safety.path) {
                    Ok(catalog) => {
                        let mut next = RpeApp::new_with_settings_path(catalog, settings_path)
                            .enable_panic_recovery();
                        reuse_denoise_gate(&mut next, denoise_gate);
                        next.status = format!(
                            "Restore failed; previous catalog reopened. {e}. Safety backup: {}",
                            safety.path.display()
                        );
                        *state = RpeAppState::Open(Box::new(next));
                    }
                    Err(rollback) => {
                        *state = RpeAppState::Recovery(Box::new(RecoveryScreen::new(
                            path,
                            format!(
                                "{e}; recovery failed: {rollback}. Preserved database: {}",
                                safety.path.display()
                            ),
                        )))
                    }
                },
            }
        }
    }
}

fn reuse_denoise_gate(app: &mut RpeApp, gate: std::sync::Arc<crate::denoise_job::DenoiseGate>) {
    develop_preview::set_denoise_gate(app.preview_state.preview_mut(), gate.clone());
    develop_preview::set_denoise_gate(app.preview_state.before_preview_mut(), gate);
}
