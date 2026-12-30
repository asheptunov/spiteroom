//! Carry out what an agent asked the open app to show.

use super::*;
use rpe_catalog::app_link::{Request, Showing};

#[path = "agent_commands.rs"]
pub(crate) mod commands;
#[path = "agent_grid.rs"]
mod grid;
#[path = "agent_comparison.rs"]
pub(crate) mod versions;

pub(crate) fn carry_out(app: &mut RpeApp, ctx: &egui::Context, request: Request) -> Showing {
    // Anything else may move the grid, which shows only in the next frame.
    let looking = request == Request::State;
    let problem = act(app, ctx, request).err();
    ctx.request_repaint();
    let develop = app.session.module() == Module::Develop && app.preview_state.agent_pair.is_none();
    let screen = describe(app, ctx);
    let grid = screen.view == "grid" && screen.dialog.is_none() && screen.new_ui;
    Showing {
        export: app.export_flow.agent.clone(),
        screen: Some(screen),
        open: app.session.active_id().filter(|_| develop),
        selected: app.session.selection().to_vec(),
        on_screen: if looking && grid {
            commands::on_screen(ctx)
        } else {
            Vec::new()
        },
        problem,
    }
}

fn describe(app: &RpeApp, ctx: &egui::Context) -> rpe_catalog::app_link::Screen {
    let new_ui = v2::enabled(ctx);
    if new_ui && app.preview_state.agent_pair.is_some() {
        return rpe_catalog::app_link::Screen {
            new_ui,
            view: "compare".into(),
            comparing_versions: versions::state(app, ctx),
            ..Default::default()
        };
    }
    let photo = app.session.module() == Module::Develop;
    let view = if photo {
        "photo"
    } else if new_ui && v2_library::comparing(app) {
        "compare"
    } else if new_ui && app.review.collections && app.browse.library_filter().is_none() {
        "collections"
    } else {
        "grid"
    };
    let dialog = if app.overlays.settings.is_some() {
        Some("settings")
    } else if app.export_flow.dialog.is_some() {
        Some("export")
    } else if app.import_flow.overlay.is_some() {
        Some("import")
    } else if crate::input_owner::dialog_open(app, ctx) {
        Some("other")
    } else {
        None
    };
    let before = app.comparison();
    let comparison = match before.shell {
        ComparisonShell::Wipe => Some("wipe"),
        ComparisonShell::Split => Some("split"),
        ComparisonShell::Single
            if before.overlay || crate::version_compare::active(app).is_some() =>
        {
            Some("overlay")
        }
        ComparisonShell::Single if before.holding_before || before.toggled_before => Some("before"),
        ComparisonShell::Single => None,
    };
    rpe_catalog::app_link::Screen {
        grid: (new_ui && view == "grid" && dialog.is_none()).then(|| grid::state(app)),
        view: view.into(),
        new_ui,
        dialog: dialog.map(String::from),
        panels: if new_ui && dialog.is_none() {
            v2_glass::open_panels(ctx, photo)
        } else {
            vec![]
        },
        tool: photo.then(|| {
            match app.tool_mode() {
                DevelopToolMode::Edit => "edit",
                DevelopToolMode::Crop => "crop",
                DevelopToolMode::Mask => "mask",
                DevelopToolMode::Versions => "versions",
            }
            .into()
        }),
        comparison: comparison.filter(|_| photo).map(String::from),
        comparing_versions: versions::state(app, ctx),
        comparing_photos: app.review.pair.filter(|_| view == "compare"),
        reviewing: photo && app.review.reviewing(),
    }
}

fn act(app: &mut RpeApp, ctx: &egui::Context, request: Request) -> Result<(), String> {
    match request {
        Request::State => {}
        Request::CompareVersions {
            id,
            versions: ids,
            mode,
        } => return versions::open(app, ctx, id, ids, mode),
        Request::CloseVersionComparison => return versions::close(app),
        Request::Command(ref name) if name == "back" && app.preview_state.agent_pair.is_some() => {
            return versions::close(app)
        }
        _ if app.preview_state.agent_pair.is_some() => {
            return Err("Close the version comparison first".into())
        }
        Request::Export {
            ids,
            folder,
            subfolder,
        } => return export_destination::request(app, ctx, ids, folder, subfolder),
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
        Request::ConfigureGrid(options) => {
            if describe(app, ctx).grid.is_none() {
                return Err("Open the New UI grid first".into());
            }
            return grid::apply(app, options);
        }
        Request::Select(ids) => {
            let (found, hidden) = shown(app, &ids);
            to_grid(app);
            app.session.select_all(&found);
            // Bring the first one into view.
            app.session.set_cursor(found.first().copied());
            app.review.grid.reveal = true;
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
        Request::Scroll(screens) => return commands::scroll(app, ctx, screens),
        Request::Panel { name, open } => {
            let photo = app.session.module() == Module::Develop;
            return v2_glass::panel(ctx, photo, &name, open);
        }
        Request::Command(name) => return commands::run(app, ctx, &name),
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
