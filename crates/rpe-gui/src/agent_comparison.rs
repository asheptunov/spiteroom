//! A comparison requested while browsing must not open the photo, choose a
//! Develop version or replace the editor's undo stack. Draw the pair over the
//! current workspace, which can therefore return exactly where it was.
use super::*;
use crate::ui_preview::comparison::{self, Side};
use crate::ui_versions::thumbs;
use egui::{Context, Id, Ui};
use rpe_catalog::app_link::{VersionComparison, VersionComparisonMode as Mode};

pub(crate) struct View {
    photo: AssetId,
    rows: [DevelopVersion; 2],
    key: Id,
}

fn shell(mode: Mode) -> ComparisonShell {
    match mode {
        Mode::Overlay => ComparisonShell::Single,
        Mode::Wipe => ComparisonShell::Wipe,
        Mode::Split => ComparisonShell::Split,
    }
}

fn mode(shell: ComparisonShell) -> Mode {
    match shell {
        ComparisonShell::Single => Mode::Overlay,
        ComparisonShell::Wipe => Mode::Wipe,
        ComparisonShell::Split => Mode::Split,
    }
}

pub(super) fn state(app: &RpeApp, ctx: &Context) -> Option<VersionComparison> {
    if let Some(view) = &app.preview_state.agent_pair {
        return Some(VersionComparison {
            id: view.photo,
            versions: view.rows.each_ref().map(|v| v.id),
            mode: mode(comparison::mode(ctx, view.key).shell),
        });
    }
    let rows = crate::version_compare::rows(app)?;
    Some(VersionComparison {
        id: rows[0].asset_id,
        versions: rows.map(|v| v.id),
        mode: mode(app.comparison().shell),
    })
}

fn load(
    app: &RpeApp,
    photo: AssetId,
    ids: [DevelopVersionId; 2],
) -> Result<[DevelopVersion; 2], String> {
    if ids[0] == ids[1] {
        return Err("Choose two different versions".into());
    }
    if app.asset(photo).is_none() {
        return Err("The app doesn't have that photo".into());
    }
    let mut versions = app
        .session
        .catalog
        .develop_versions(photo)
        .map_err(|e| e.to_string())?;
    let mut take = |id| {
        let at = versions
            .iter()
            .position(|v| v.id == id)
            .ok_or("That version is no longer available")?;
        Ok::<_, String>(versions.swap_remove(at))
    };
    Ok([take(ids[0])?, take(ids[1])?])
}

pub(super) fn open(
    app: &mut RpeApp,
    ctx: &Context,
    photo: AssetId,
    ids: [DevelopVersionId; 2],
    requested: Option<Mode>,
) -> Result<(), String> {
    if !v2::enabled(ctx) {
        return Err("Version comparison requires New UI".into());
    }
    let rows = load(app, photo, ids)?;
    let mode = requested.unwrap_or(Mode::Split);
    // Reuse the editable view if B is already being edited. Otherwise neither
    // supplied ID may implicitly replace the working version.
    if app.preview_state.agent_pair.is_none()
        && app.develop.working_id == Some(photo)
        && app.develop.working_version == Some(ids[1])
        && crate::version_compare::open(app, ids[0])
    {
        app.set_comparison_shell(shell(mode));
        return Ok(());
    }
    let key = Id::new(("compare versions", app.session.catalog.path(), photo, ids));
    comparison::set_mode(ctx, key, shell(mode));
    app.preview_state.agent_pair = Some(Box::new(View { photo, rows, key }));
    Ok(())
}

pub(super) fn close(app: &mut RpeApp) -> Result<(), String> {
    if app.preview_state.agent_pair.take().is_some() || crate::version_compare::close(app) {
        Ok(())
    } else {
        Err("No versions are being compared".into())
    }
}

/// Called after the catalog change token advances, never once per paint.
pub(crate) fn refresh(app: &mut RpeApp) {
    if let Some(mut view) = app.preview_state.agent_pair.take() {
        let ids = view.rows.each_ref().map(|v| v.id);
        match load(app, view.photo, ids) {
            Ok(rows) => {
                view.rows = rows;
                app.preview_state.agent_pair = Some(view);
            }
            Err(error) => app.status = error,
        }
    }
}

fn side(
    app: &RpeApp,
    ui: &Ui,
    asset: &Asset,
    row: &DevelopVersion,
    shell: ComparisonShell,
) -> Side {
    let mut label = row.name.clone();
    let mut settings = row.develop.clone();
    comparison::align(&mut settings, &mut label, &asset.develop, shell);
    let ready = thumbs::version(ui, app, asset, row.id, &settings);
    let error = matches!(ready, Some(None)).then(|| crate::edited_thumb::UNAVAILABLE.to_owned());
    let texture = ready.flatten();
    let full = texture.as_ref().map_or_else(
        || asset_preview_full_size(asset),
        egui::TextureHandle::size_vec2,
    );
    Side {
        label,
        full,
        texture,
        error,
    }
}

pub(crate) fn show(app: &mut RpeApp, ui: &mut Ui) -> bool {
    let Some(view) = app.preview_state.agent_pair.as_ref() else {
        return false;
    };
    let Some(asset) = app.asset(view.photo) else {
        app.preview_state.agent_pair = None;
        return false;
    };
    let ctx = ui.ctx().clone();
    let mut done = ctx.input(|i| {
        i.key_pressed(egui::Key::Escape)
            || i.pointer.button_clicked(egui::PointerButton::Extra1)
            || app
                .settings_flow
                .keymap
                .actions(InputContext::App, i)
                .contains(&Action::Back)
    });
    egui::CentralPanel::default()
        .frame(v2::workspace_frame(&ctx))
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                done |= v2::icon(ui, "Close version comparison", "close").clicked();
                ui.add(egui::Label::new(asset.display_name()).truncate());
            });
            let shell = comparison::mode(&ctx, view.key).shell;
            let sides = view
                .rows
                .each_ref()
                .map(|row| side(app, ui, asset, row, shell));
            comparison::pair(app, ui, view.key, sides, true);
        });
    if done {
        app.preview_state.agent_pair = None;
        ctx.request_repaint();
    }
    true
}
