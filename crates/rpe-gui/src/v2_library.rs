//! The gallery and its four contextual surfaces. Import events are the
//! first collections: drill into one with the existing catalog filter.
use super::*;
use crate::v2_glass::{close, Side};
#[path = "v2_library_filter.rs"]
mod filter;
#[path = "v2_library_review.rs"]
mod review;
#[path = "v2_library_select.rs"]
mod select;
#[path = "v2_library_strips.rs"]
mod strips;
pub(crate) use strips::{photo_action, photo_actions};
#[path = "v2_library_sweep.rs"]
mod sweep;
pub(crate) use sweep::deselect;
#[path = "v2_library_tiles.rs"]
mod tiles;
pub(crate) use review::{review_action, step, Review};
pub(crate) use select::{comparing, selected, source};

const LABELS: [(ColorLabel, &str); 6] = [
    (ColorLabel::Red, "Red"),
    (ColorLabel::Yellow, "Yellow"),
    (ColorLabel::Green, "Green"),
    (ColorLabel::Blue, "Blue"),
    (ColorLabel::Purple, "Purple"),
    (ColorLabel::None, "Unlabeled"),
];

pub(crate) fn title(app: &RpeApp, _ctx: &egui::Context) -> (String, String, bool) {
    if comparing(app) {
        return ("Compare".into(), "Original previews".into(), true);
    }
    let scope = app.browse.library_filter();
    let name = match scope {
        Some(LibraryFilter::Folder(rpe_catalog::FolderFilter::Known(path))) => path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        Some(LibraryFilter::Folder(_)) => "Unknown folder".into(),
        Some(LibraryFilter::Import(ImportFilter::Known(id))) => app
            .imports
            .iter()
            .find(|i| i.id == *id)
            .map(import_name)
            .unwrap_or_else(|| "Import".into()),
        Some(LibraryFilter::Import(_)) => "Earlier photos".into(),
        None if app.review.collections => "Collections".into(),
        None => "Library".into(),
    };
    let filtered = app.browse.cull_filter().is_active();
    let count = if scope.is_none() && !filtered {
        app.assets.len()
    } else {
        app.browse.visible_count(&app.assets)
    };
    let unit = if count == 1 { "photo" } else { "photos" };
    let suffix = if filtered { "   ·   Filtered" } else { "" };
    (
        name,
        format!("{count} {unit}{suffix}"),
        scope.is_some() || app.review.collections,
    )
}

fn import_name(info: &ImportInfo) -> String {
    let date = info
        .started_at
        .get(..16)
        .unwrap_or(&info.started_at)
        .replace('T', " ");
    info.source
        .as_deref()
        .and_then(|s| Path::new(s).file_name())
        .map(|f| format!("{}   ·   {date}", f.to_string_lossy()))
        .unwrap_or(date)
}

pub(crate) fn back(app: &mut RpeApp, _ctx: &egui::Context) {
    if app.review.pair.take().is_some() {
        return;
    }
    if app.browse.library_filter().is_some() {
        app.set_library_filter(None);
    } else {
        app.review.collections = false;
    }
}

pub(crate) fn grid(app: &mut RpeApp, ui: &mut egui::Ui) {
    app.review.finish();
    app.thumbs.pump(ui.ctx());
    if let Some(pair) = app.review.pair {
        if pair.iter().all(|id| app.asset(*id).is_some()) {
            select::compare(app, ui, pair);
            return;
        }
        app.review.pair = None;
    }
    sweep::begin(app, ui);
    sweep::background(app, ui);
    if app.assets.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.5 - 38.).max(0.));
            ui.heading("Your library is empty");
            ui.add_space(10.);
            if ui.button("Import photos…").clicked() {
                app.open_import_overlay();
            }
        });
        return;
    }
    let visible = app.visible_assets_ordered();
    if visible.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.5 - 38.).max(0.));
            ui.label("No photos match");
            if ui.button("Show all photos").clicked() {
                app.set_cull_filter(CullFilter::default());
                app.set_library_filter(None);
            }
        });
        return;
    }
    if app.review.collections && app.browse.library_filter().is_none() {
        let collections = tiles::collections(&visible, &app.imports);
        spill(ui, |ui| tiles::overviews(app, ui, &collections));
    } else {
        let sections = app.group_sections(&visible);
        spill(ui, |ui| tiles::gallery(app, ui, &sections));
    }
}

pub(crate) fn panel(app: &mut RpeApp, side: Side, ui: &mut egui::Ui) {
    match (app.session.module(), side) {
        (Module::Library, Side::Left) => {
            if let Some(collections) = crate::v2::segment(
                ui,
                egui::Id::new("browse destination"),
                app.review.collections,
                &[(false, "Library"), (true, "Collections")],
            ) {
                app.set_library_filter(None);
                app.review.collections = collections;
                app.session.select([]);
                app.review.anchor = None;
                app.review.pair = None;
                close(ui.ctx());
            }
            ui.separator();
            if ui.button("Import photos…").clicked() {
                app.open_import_overlay();
                close(ui.ctx());
            }
            ui.separator();
            let old = app.browse.library_filter().cloned();
            app.library_sidebar(ui);
            if old.as_ref() != app.browse.library_filter() {
                app.review.collections = false;
                app.review.pair = None;
                keep_visible(app);
            }
        }
        (Module::Library, Side::Top) => filter::show(app, ui),
        (Module::Library, Side::Right) => properties(app, ui),
        (Module::Library, Side::Bottom) => {
            select::actions(app, ui);
            let ids = app.selection_order();
            if ui
                .add_enabled(
                    !ids.is_empty(),
                    egui::Button::new(format!("Review all ({})", ids.len())),
                )
                .clicked()
            {
                review::start(app, ids);
                close(ui.ctx());
            }
            if app.session.selection_len() > 1
                && ui
                    .button(format!("Review selected ({})", app.session.selection_len()))
                    .clicked()
            {
                let selected = app
                    .selection_order()
                    .into_iter()
                    .filter(|id| app.session.is_selected(*id))
                    .collect();
                review::start(app, selected);
                close(ui.ctx());
            }
        }
        (Module::Develop, Side::Left) => tiles::filmstrip(app, ui),
        (Module::Develop, Side::Masks | Side::Versions) => strips::show(app, side, ui),
        (Module::Develop, Side::Bottom) => review::evaluate(app, ui),
        _ => {}
    }
}

fn properties(app: &mut RpeApp, ui: &mut egui::Ui) {
    let n = selected(app);
    select::compare_button(app, ui);
    ui.label(format!("{n} selected"));
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                app.session.active_id().is_some(),
                egui::Button::new("Open photo"),
            )
            .clicked()
        {
            app.session.enter_module(Module::Develop);
            close(ui.ctx());
        }
        if ui.button("Select all").clicked() {
            app.session.select_all(&app.selection_order());
        }
        if ui
            .add_enabled(
                !app.export_targets().is_empty(),
                egui::Button::new("Export…"),
            )
            .clicked()
        {
            app.open_export_dialog();
            close(ui.ctx());
        }
        if ui
            .add_enabled(n > 0, egui::Button::new("Delete…"))
            .clicked()
        {
            app.open_delete_prompt();
            close(ui.ctx());
        }
    });
    ui.separator();
    if n > 1 {
        review::marks(app, ui);
    }
    app.library_metadata_panel(ui);
    if ui.button("Manage tags…").clicked() {
        app.open_manage_tags_overlay();
        close(ui.ctx());
    }
}

fn spill(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
    let inner = ui.max_rect();
    let outer = ui.clip_rect();
    let rect = egui::Rect::from_min_max(
        egui::pos2(inner.left(), outer.top()),
        egui::pos2(inner.right(), outer.bottom()),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let gap = (inner.top() - outer.top()).max(0.);
    child.data_mut(|d| d.insert_temp(egui::Id::new("gallery padding"), gap));
    draw(&mut child);
    if gap < 1. {
        return;
    }
    for y in [0., 1.] {
        let mut mesh = egui::Mesh::default();
        let points = if y == 0. {
            [outer.top(), inner.top()]
        } else {
            [outer.bottom(), inner.bottom()]
        };
        for (at, color) in points.into_iter().zip([
            if crate::v2::light(ui.ctx()) {
                egui::Color32::from_gray(237)
            } else {
                egui::Color32::from_rgb(33, 33, 35)
            },
            egui::Color32::TRANSPARENT,
        ]) {
            for x in [inner.left(), inner.right()] {
                mesh.colored_vertex(egui::pos2(x, at), color);
            }
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(2, 1, 3);
        ui.painter().add(mesh);
    }
}

// A bulk action in a filtered view must never include hidden photos.
fn keep_visible(app: &mut RpeApp) {
    let visible: std::collections::HashSet<_> = app.visible_asset_ids().into_iter().collect();
    let ids: Vec<_> = app
        .session
        .selection()
        .iter()
        .copied()
        .filter(|id| visible.contains(id))
        .collect();
    if ids.len() != app.session.selection_len() {
        app.session.select(ids);
    }
}

#[cfg(test)]
#[path = "v2_library_tests.rs"]
mod tests;
