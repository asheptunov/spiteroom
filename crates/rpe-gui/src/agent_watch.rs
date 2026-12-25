//! Show an agent's changes in the open app.
//!
//! An agent works on the catalog from its own process. While its folder exists
//! beside the catalog, look for saves from elsewhere and reload after them.

use super::*;
use std::path::PathBuf;

/// Seconds between looks. A change must also hold still this long, so a batch
/// of many saves causes one reload.
const EVERY: f64 = 0.7;
/// Seconds between looks for a first agent, before one has used this catalog.
const IDLE: f64 = 4.0;

#[derive(Clone, Default)]
struct Watch {
    catalog: PathBuf,
    next: f64,
    /// What the app is showing.
    shown: i64,
    /// What the last look found.
    seen: i64,
}

pub(crate) fn poll(app: &mut RpeApp, ctx: &egui::Context) {
    let Some(path) = app.session.catalog.path().map(PathBuf::from) else {
        return;
    };
    let id = egui::Id::new("agent_watch");
    let mut watch: Watch = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let now = ctx.input(|i| i.time);
    if watch.catalog == path && now < watch.next {
        return;
    }
    let Ok(token) = rpe_catalog::external::change_token(&app.session.catalog) else {
        return;
    };
    if watch.catalog != path {
        watch = Watch {
            catalog: path.clone(),
            shown: token,
            seen: token,
            ..Default::default()
        };
    }
    let agent = rpe_catalog::external::agent_folder(&path).is_dir();
    let wait = if agent { EVERY } else { IDLE };
    watch.next = now + wait;
    // An idle app draws nothing, so ask to be woken for the next look.
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
    if agent {
        if token != watch.shown && token == watch.seen && !busy(app, ctx) {
            reload(app);
            watch.shown = token;
        }
    } else {
        watch.shown = token;
    }
    watch.seen = token;
    ctx.data_mut(|d| d.insert_temp(id, watch));
}

/// Whether the user is in the middle of something a reload would disturb.
fn busy(app: &RpeApp, ctx: &egui::Context) -> bool {
    ctx.input(|i| i.pointer.any_down())
        || ctx.egui_wants_keyboard_input()
        || app.canvas.crop().is_some()
        || app.canvas.mask().is_some()
        || (app.develop.working_id.is_some()
            && app.develop.working() != &app.develop.history.settled)
}

fn reload(app: &mut RpeApp) {
    app.reload_assets();
    if let Some(id) = app.develop.working_id {
        if let Ok(version) = app.session.catalog.active_develop_version(id) {
            if app.develop.working_version != Some(version.id) {
                app.finish_version_change(id, version);
            } else if let Ok(versions) = app.session.catalog.develop_versions(id) {
                app.develop.develop_versions = versions;
            }
        }
    }
    app.status = "Updated with your agent's changes".to_string();
}

#[cfg(test)]
#[path = "agent_watch_tests.rs"]
mod tests;
