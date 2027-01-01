//! Show an agent's changes in the open app.
//!
//! An agent works on the catalog from its own process. While its folder exists
//! beside the catalog, look for saves from elsewhere and reload after them, and
//! for requests to show something.

use super::*;
use rpe_catalog::app_link::{Request, Showing};
use std::path::PathBuf;

#[path = "agent_presence.rs"]
pub(crate) mod presence;

/// Seconds between looks. A change must also hold still this long, so a batch
/// of many saves causes one reload.
const EVERY: f64 = 0.7;
/// Seconds between looks for a first agent, before one has used this catalog.
const IDLE: f64 = 4.0;
/// Seconds between looks while an agent is asking for things.
const LIVELY: f64 = 0.15;
/// How long after a request to keep looking that often.
const LIVELY_FOR: f64 = 60.0;

#[derive(Clone, Default)]
struct Watch {
    catalog: PathBuf,
    next: f64,
    /// What the app is showing.
    shown: i64,
    /// What the last look found.
    seen: i64,
    lively_until: f64,
}

pub(crate) fn poll(app: &mut RpeApp, ctx: &egui::Context) {
    let Some(path) = app.session.catalog.path().map(PathBuf::from) else {
        return;
    };
    presence::update(app, ctx, &path);
    let id = egui::Id::new("agent_watch");
    let mut watch: Watch = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let now = ctx.input(|i| i.time);
    if watch.catalog == path && now < watch.next {
        // This frame replaces the wake-up that the last look asked for.
        wake(ctx, watch.next - now);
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
    let requests = if agent {
        rpe_catalog::app_link::take(&path)
    } else {
        Vec::new()
    };
    if !requests.is_empty() {
        watch.lively_until = now + LIVELY_FOR;
    }
    let wait = match agent {
        true if now < watch.lively_until => LIVELY,
        true => EVERY,
        // An agent may be about to ask for the first time.
        false if presence::allowed(app) => EVERY,
        false => IDLE,
    };
    watch.next = now + wait;
    // An idle app draws nothing, so ask to be woken for the next look.
    wake(ctx, wait);
    if agent {
        // A request comes after the saves it is about, so there is nothing to wait for.
        let settled = token == watch.seen || !requests.is_empty();
        // Import commits use a second connection too. Its changes arrive
        // through the importer, so don't reload on top of its pending ids.
        if token != watch.shown && settled && !busy(app, ctx) && !app.import_flow.importer.is_busy()
        {
            reload(app);
            watch.shown = token;
        }
    } else {
        watch.shown = token;
    }
    watch.seen = token;
    for (to, request) in requests {
        let showing = if request != Request::State && (busy(app, ctx) || blocked(app, ctx)) {
            Showing {
                problem: Some("The user is in the middle of something in the app".into()),
                ..crate::agent_requests::carry_out(app, ctx, Request::State)
            }
        } else {
            crate::agent_requests::carry_out(app, ctx, request)
        };
        if let Err(e) = rpe_catalog::app_link::answer(&to, &showing) {
            app.status = format!("Couldn't answer your agent: {e}");
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, watch));
}

fn wake(ctx: &egui::Context, after: f64) {
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(after));
}

/// Whether the user is in the middle of something a reload would disturb.
fn busy(app: &RpeApp, ctx: &egui::Context) -> bool {
    ctx.input(|i| i.pointer.any_down())
        || ctx.text_edit_focused()
        || app.canvas.crop().is_some()
        || (app.develop.working_id.is_some()
            && app.develop.working() != &app.develop.history.settled)
}

fn blocked(app: &mut RpeApp, ctx: &egui::Context) -> bool {
    crate::input_owner::blocks_shortcuts(app, ctx)
}

fn reload(app: &mut RpeApp) {
    app.reload_assets();
    crate::agent_requests::versions::refresh(app);
    if let Some(id) = app.develop.working_id {
        if let Ok(version) = app.session.catalog.active_develop_version(id) {
            if app.develop.working_version != Some(version.id) {
                app.finish_version_change(id, version);
            } else {
                same_version(app, id, version);
            }
        }
    }
    app.status = "Updated with your agent's changes".to_string();
}

/// Take in a change to the version on screen as one more undo step.
fn same_version(app: &mut RpeApp, id: AssetId, version: DevelopVersion) {
    let previous = app.develop.history.settled.clone();
    app.load_version_state(id, version);
    if app.develop.working() != &previous {
        crate::timeline::push_edit(app, previous);
        app.develop.history.settled = app.develop.working().clone();
    }
}

#[cfg(test)]
#[path = "agent_watch_tests.rs"]
mod tests;
