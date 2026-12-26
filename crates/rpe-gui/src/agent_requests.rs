//! Carry out what an agent asked the open app to show.

use super::*;
use rpe_catalog::app_link::{Request, Showing};

pub(crate) fn carry_out(app: &mut RpeApp, ctx: &egui::Context, request: Request) -> Showing {
    let problem = act(app, ctx, request).err();
    ctx.request_repaint();
    let develop = app.session.module() == Module::Develop;
    Showing {
        open: app.session.active_id().filter(|_| develop),
        selected: app.session.selection().to_vec(),
        problem,
    }
}

fn act(app: &mut RpeApp, ctx: &egui::Context, request: Request) -> Result<(), String> {
    match request {
        Request::State => {}
        Request::Open(id) => {
            if app.asset(id).is_none() {
                return Err("The app doesn't have that photo".into());
            }
            v2_library::open(app, id);
        }
        Request::Next | Request::Previous => {
            let before = app.session.active_id();
            if app.session.module() != Module::Develop || before.is_none() {
                return Err("No photo is open".into());
            }
            let next = request == Request::Next;
            app.navigate(if next { 1 } else { -1 });
            if app.session.active_id() == before {
                let end = if next { "last" } else { "first" };
                return Err(format!("That is the {end} photo"));
            }
        }
        Request::Grid => to_grid(app),
        Request::Select(ids) => {
            let (found, hidden) = shown(app, &ids);
            to_grid(app);
            app.session.select_all(&found);
            return hidden;
        }
        Request::Review(ids) => {
            let (found, hidden) = shown(app, &ids);
            if found.is_empty() {
                return hidden;
            }
            if v2::enabled(ctx) {
                v2_library::start_review(app, found);
            } else {
                app.session.select_all(&found);
                app.session.set_active(found[0]);
                app.session.enter_module(Module::Develop);
            }
            return hidden;
        }
    }
    Ok(())
}

fn to_grid(app: &mut RpeApp) {
    app.set_develop_tool_mode(DevelopToolMode::Edit);
    app.preview_state.filmstrip_mut().set_fullscreen(false);
    app.session.enter_module(Module::Library);
}

/// The asked-for photos in the order on screen, without any a filter hides.
fn shown(app: &RpeApp, ids: &[AssetId]) -> (Vec<AssetId>, Result<(), String>) {
    let wanted: std::collections::HashSet<_> = ids.iter().copied().collect();
    let mut found = app.selection_order();
    found.retain(|id| wanted.contains(id));
    let hidden = wanted.len() - found.len();
    let result = match hidden {
        0 => Ok(()),
        n => Err(format!(
            "{n} of those photos aren't in the current view. A filter may be hiding them"
        )),
    };
    (found, result)
}
