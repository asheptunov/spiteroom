//! Catalog preferences and per-catalog Library persistence.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct CatalogPreferences {
    pub recent: Vec<PathBuf>,
}

impl CatalogPreferences {
    pub fn load(path: Option<&Path>) -> Self {
        path.and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn remember(&mut self, path: PathBuf, destination: Option<&Path>) -> Result<(), String> {
        self.recent.retain(|p| p != &path);
        self.recent.insert(0, path);
        self.recent.truncate(10);
        if let Some(destination) = destination {
            settings::write_replaceable(
                destination,
                &serde_json::to_string_pretty(self).map_err(|e| e.to_string())?,
            )?;
        }
        Ok(())
    }
}

pub(crate) fn preferences_path() -> Option<PathBuf> {
    settings::settings_path().map(|p| p.with_file_name("catalogs.json"))
}

pub(crate) fn absolute(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|e| e.to_string())
}

pub(crate) enum CatalogRequest {
    Open(PathBuf),
    New(PathBuf),
    Restore(BackupInfo),
}

#[derive(Default)]
pub(crate) struct CatalogFlow {
    pub relink: Option<crate::app_library::relink_job::Job>,
    pub reconnect: Option<crate::catalog_reconnect::Reconnect>,
    pub albums: rpe_catalog::collections::Collections,
    pub upgrade: Option<Box<crate::catalog_upgrade::Notice>>,
    pub settings_open: bool,
    pub request: Option<CatalogRequest>,
    pub approved: bool,
    pub error: Option<String>,
    pub backups: Vec<BackupInfo>,
    pub saved_library: String,
    pub preferences_path: Option<PathBuf>,
    pub preferences: CatalogPreferences,
    pub mask_entry: Option<DevelopSettings>,
    pub waited_for_jobs: bool,
}

#[derive(Serialize, Deserialize)]
struct LibraryState {
    browse: LibraryBrowse,
    selection: Vec<AssetId>,
    active: Option<AssetId>,
    #[serde(default)]
    cursor: Option<AssetId>,
    #[serde(default)]
    collapsed_folders: std::collections::BTreeSet<PathBuf>,
}

pub(crate) fn restore_library(app: &mut RpeApp) {
    match rpe_catalog::management::load_library_state(&app.session.catalog) {
        Ok(Some(json)) => match serde_json::from_str::<LibraryState>(&json) {
            Ok(state) => {
                app.browse = state.browse;
                v2_library::albums::resolve_filter(app);
                app.settings_flow.settings.collapsed_folders = state.collapsed_folders;
                let ids: Vec<_> = state
                    .selection
                    .into_iter()
                    .filter(|id| app.asset(*id).is_some())
                    .collect();
                app.session.select(ids);
                if let Some(id) = state.active.filter(|id| app.asset(*id).is_some()) {
                    if app.session.is_selected(id) {
                        app.session.set_active(id);
                    } else {
                        app.session.set_cursor(Some(id));
                    }
                }
                if let Some(id) = state
                    .cursor
                    .filter(|id| Some(*id) != app.session.cursor() && app.asset(*id).is_some())
                {
                    app.session.set_cursor(Some(id));
                }
                app.catalog_flow.saved_library = json;
            }
            Err(e) => app.status = format!("Couldn't restore Library state: {e}"),
        },
        Ok(None) => {}
        Err(e) => app.status = format!("Couldn't read Library state: {e}"),
    }
}

pub(crate) fn save_library(app: &mut RpeApp) -> Result<(), String> {
    let json = serde_json::to_string(&LibraryState {
        browse: app.browse.clone(),
        selection: app.session.selection().to_vec(),
        active: app.session.active_id(),
        cursor: app.session.cursor(),
        collapsed_folders: app.settings_flow.settings.collapsed_folders.clone(),
    })
    .map_err(|e| e.to_string())?;
    if json != app.catalog_flow.saved_library {
        rpe_catalog::management::save_library_state(&app.session.catalog, &json)
            .map_err(|e| e.to_string())?;
        app.catalog_flow.saved_library = json;
    }
    Ok(())
}

/// Translate only the managed folder filter and its expansion state. Treat
/// separators in a saved Windows binding as Windows separators on other hosts.
pub(crate) fn remounted_view(json: &str, old: &Path, new: &Path) -> Option<String> {
    let mut state: LibraryState = serde_json::from_str(json).ok()?;
    let translate = |path: &mut PathBuf| {
        let windows = old.to_string_lossy().contains('\\');
        let normalize = |p: &Path| {
            if windows {
                PathBuf::from(p.to_string_lossy().replace('\\', "/"))
            } else {
                p.to_owned()
            }
        };
        if let Ok(rest) = normalize(path).strip_prefix(normalize(old)) {
            if (rest.as_os_str().is_empty()
                || rest.starts_with(rpe_core::brand::MANAGED_LIBRARY_DIR))
                && rest
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                *path = new.to_owned();
                path.extend(rest.components());
            }
        }
    };
    if let Some(LibraryFilter::Folder(rpe_catalog::FolderFilter::Known(mut folder))) =
        state.browse.library_filter().cloned()
    {
        translate(&mut folder);
        state.browse.set_library_filter(Some(LibraryFilter::Folder(
            rpe_catalog::FolderFilter::Known(folder),
        )));
    }
    state.collapsed_folders = state
        .collapsed_folders
        .into_iter()
        .map(|mut p| {
            translate(&mut p);
            p
        })
        .collect();
    serde_json::to_string(&state).ok()
}

pub(crate) fn prepare_switch(app: &mut RpeApp) -> Result<(), String> {
    if app.import_flow.importer.is_busy()
        || app.export_flow.exporter.is_busy()
        || app.subject.is_busy()
        || app.overlays.rename.is_busy()
    {
        return Err("Finish the import, export, rename, or subject selection before changing catalogs. You can cancel an import in its progress panel, then retry.".into());
    }
    if app.overlays.copy.is_busy() {
        return Err("Photos are still copying to a folder. Cancel the copy or wait for it to finish, then retry.".into());
    }
    if app.overlays.moving_originals() {
        return Err(format!(
            "Files are still moving to the {}. Change catalogs when that is done.",
            crate::originals_flow::TRASH
        ));
    }
    if app.crop_edit().is_some() || app.mask_edit().is_some() {
        return Err("Apply or discard the current edit mode before changing catalogs.".into());
    }
    if app
        .overlays
        .settings
        .as_ref()
        .is_some_and(SettingsOverlay::is_dirty)
    {
        return Err("Apply or discard your unsaved Settings before changing catalogs.".into());
    }
    if app.develop.working_id.is_some() && !app.persist_working(DevelopAction::ExternalUpdate) {
        return Err(app.status.clone());
    }
    save_library(app)
}
