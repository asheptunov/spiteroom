//! The saved destination belongs to the catalog in this user's settings.
//! A chat request can suggest a one-off folder but cannot grant access to it.
use super::*;
use rpe_catalog::app_link::{ExportReport, ExportState};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[path = "export_location_controls.rs"]
mod controls;
pub(crate) use controls::permission;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Location {
    folder: Option<PathBuf>,
    subfolder: String,
}

impl Location {
    fn validate(&self) -> Result<(), String> {
        if let Some(dir) = &self.folder {
            if !dir.is_absolute()
                || dir
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                || dir.to_string_lossy().chars().any(char::is_control)
            {
                return Err("Choose a folder using its full path.".into());
            }
        }
        let name = &self.subfolder;
        if !name.is_empty()
            && (name.trim() != name
                || name.ends_with('.')
                || name.contains(['/', '\\', ':'])
                || name.chars().any(char::is_control))
        {
            return Err(
                "Enter one folder name without slashes, extra spaces or a trailing period.".into(),
            );
        }
        Ok(())
    }

    fn directory(&self, source: &Path) -> Result<PathBuf, String> {
        self.validate()?;
        let root = self
            .folder
            .as_deref()
            .or_else(|| source.parent())
            .ok_or("The photo has no parent folder.")?;
        if !root.is_dir() {
            return Err(format!("Folder unavailable: {}", root.display()));
        }
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        if self.subfolder.is_empty() {
            return Ok(root);
        }
        let child = root.join(&self.subfolder);
        match std::fs::create_dir(&child) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Couldn't create {}: {e}", child.display())),
        }
        let resolved = child.canonicalize().map_err(|e| e.to_string())?;
        if !resolved.is_dir() || resolved.parent() != Some(root.as_path()) {
            return Err("Choose a subfolder inside the export folder.".into());
        }
        Ok(resolved)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    location: Location,
    approved: bool,
}

fn key(app: &RpeApp) -> Option<String> {
    let path = app.session.catalog.path()?.canonicalize().ok()?;
    Some(format!("export:{}", path.to_str()?))
}

fn saved(app: &RpeApp) -> Saved {
    key(app)
        .and_then(|k| app.settings_flow.settings.extra.get(&k))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

fn save(app: &mut RpeApp, value: Saved) -> Result<(), String> {
    let Some(k) = key(app) else {
        return Err("Open a saved catalog to remember this choice.".into());
    };
    let data = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let old = app.settings_flow.settings.extra.insert(k.clone(), data);
    if let Err(e) = app.persist_settings() {
        let extra = &mut app.settings_flow.settings.extra;
        extra.remove(&k);
        if let Some(v) = old {
            extra.insert(k, v);
        }
        return Err(e);
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Choice {
    location: Location,
    selected_folder: bool,
    request: bool,
    once: bool,
    remember: bool,
    pub(crate) error: Option<String>,
}

impl Choice {
    pub(crate) fn new(app: &RpeApp) -> Self {
        let location = saved(app).location;
        Self {
            selected_folder: location.folder.is_some(),
            location,
            request: false,
            once: false,
            remember: false,
            error: None,
        }
    }
}

pub(crate) fn request(
    app: &mut RpeApp,
    ctx: &egui::Context,
    ids: Vec<AssetId>,
    folder: Option<PathBuf>,
    subfolder: Option<String>,
) -> Result<(), String> {
    if !crate::agent_watch::presence::allowed(app) {
        return Err("AI agent access is off.".into());
    }
    if app.export_flow.dialog.is_some()
        || app.export_flow.exporter.is_busy()
        || app.overlays.rename.is_busy()
    {
        return Err("Finish the current export or rename first.".into());
    }
    let mut unique = HashSet::new();
    if ids.is_empty()
        || ids
            .iter()
            .any(|&id| !unique.insert(id) || app.asset(id).is_none())
    {
        return Err("Choose distinct photos from the open catalog.".into());
    }
    let default = saved(app);
    let explicit = folder.is_some() || subfolder.is_some();
    if subfolder.as_deref() == Some("") {
        return Err("Enter a subfolder name.".into());
    }
    let location = if explicit {
        Location {
            folder,
            subfolder: subfolder.unwrap_or_default(),
        }
    } else {
        default.location.clone()
    };
    location.validate()?;
    let once = location != default.location;
    let auto = default.approved && !once;
    let choice = Choice {
        selected_folder: location.folder.is_some(),
        location,
        request: true,
        once,
        remember: false,
        error: None,
    };
    if auto {
        launch(
            app,
            ctx,
            &ids,
            ExportFormat::Jpeg {
                quality: DEFAULT_JPEG_QUALITY,
            },
            None,
            &choice,
        )?;
    } else {
        app.open_export_dialog_for(ids);
        app.export_flow.dialog.as_mut().unwrap().destination = choice;
    }
    app.export_flow.agent = Some(ExportReport {
        export_id: format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ),
        state: if auto {
            ExportState::Exporting
        } else {
            ExportState::AwaitingApproval
        },
        exported: 0,
        failed: 0,
        files: vec![],
        errors: vec![],
    });
    Ok(())
}

pub(crate) fn launch(
    app: &mut RpeApp,
    ctx: &egui::Context,
    ids: &[AssetId],
    format: ExportFormat,
    profile: Option<ui_export_profile::Output>,
    choice: &Choice,
) -> Result<(), String> {
    if choice.request && !crate::agent_watch::presence::allowed(app) {
        return Err("AI agent access is off.".into());
    }
    if app.export_flow.exporter.is_busy() || app.overlays.rename.is_busy() {
        return Err("Finish the current export or rename first.".into());
    }
    choice.validate()?;
    app.commit_edit();
    let jobs = app.folder_jobs(ids, format, |source| choice.location.directory(source))?;
    let old = saved(app);
    if !choice.request && old.location != choice.location {
        save(
            app,
            Saved {
                location: choice.location.clone(),
                approved: false,
            },
        )?;
    } else if choice.request && !choice.once && choice.remember && old.location == choice.location {
        save(
            app,
            Saved {
                approved: true,
                ..old
            },
        )?;
    }
    app.dispatch_export(ctx, jobs, format, profile);
    if choice.request {
        if let Some(report) = &mut app.export_flow.agent {
            report.state = ExportState::Exporting;
        }
    }
    Ok(())
}

pub(crate) fn canceled(app: &mut RpeApp) {
    if let Some(r) = &mut app.export_flow.agent {
        if r.state == ExportState::AwaitingApproval {
            r.state = ExportState::Canceled;
        }
    }
}

pub(crate) fn finished(app: &mut RpeApp, outcome: &export::ExportOutcome) {
    let Some(report) = app
        .export_flow
        .agent
        .as_mut()
        .filter(|r| r.state == ExportState::Exporting)
    else {
        return;
    };
    report.state = if outcome.canceled {
        ExportState::Canceled
    } else {
        ExportState::Finished
    };
    report.exported = outcome.exported.len();
    report.failed = outcome.failed.len();
    report.files = outcome.exported.iter().take(40).cloned().collect();
    report.errors = outcome
        .failed
        .iter()
        .take(10)
        .map(|(p, e)| format!("{}: {e}", p.display()))
        .collect();
}

#[cfg(test)]
#[path = "export_destination_tests.rs"]
mod tests;
