//! The gallery and its four contextual surfaces. Import events are the
//! first collections: drill into one with the existing catalog filter.
use super::*;
use crate::v2_glass::{close, Side};
#[path = "v2_library_albums.rs"]
pub(crate) mod albums;
#[path = "v2_library_history.rs"]
mod history;
#[path = "v2_library_shoots.rs"]
pub(crate) mod shoots;
use history::record_collection;
pub(crate) use history::{
    change_photos, clear_redo, gallery_action, gallery_actions, mark_photos, newest_mark,
    record_edits, record_rename, stamp_edit, travel_mark, Edit,
};
#[path = "v2_library_filter.rs"]
pub(crate) mod filter;
#[path = "v2_library_review.rs"]
mod review;
#[path = "v2_library_select.rs"]
mod select;
pub(crate) use select::compare_button;
#[path = "v2_library_cards.rs"]
mod cards;
#[path = "v2_library_cursor.rs"]
pub(crate) mod cursor;
#[path = "v2_grid_keys.rs"]
pub(crate) mod grid_keys;
#[path = "v2_library_picks.rs"]
pub(crate) mod picks;
#[path = "v2_library_strips.rs"]
mod strips;
#[path = "v2_library_tags.rs"]
mod tags;
pub(crate) use strips::{finish_tool, photo_action, photo_actions};
#[path = "v2_library_sweep.rs"]
mod sweep;
/// Escape closes the pair first, leaving its gallery selection intact.
pub(crate) fn escape(app: &mut RpeApp) -> bool {
    if app.session.module() != Module::Library {
        return false;
    }
    if app.review.pair.take().is_none() {
        sweep::deselect(app);
    }
    true
}
#[path = "v2_library_filmstrip.rs"]
mod filmstrip;
#[path = "v2_library_tiles.rs"]
mod tiles;
#[cfg(test)]
pub(crate) use filmstrip::filmstrip as filmstrip_for_test;
pub(crate) use review::{apply_mark, open, start as start_review, step, Review};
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
        return ("Compare".into(), "2 photos".into(), true);
    }
    let scope = app.browse.library_filter();
    let mut name = match scope {
        Some(LibraryFilter::Album { name, .. }) => name.clone(),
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
    if let Some(LibraryFilter::Import(f)) = scope {
        if let Some(alias) = albums::alias(app, *f) {
            name = alias;
        }
    }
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
    albums::dialog(app, ui.ctx());
    sweep::begin(app, ui);
    sweep::background(app, ui);
    let overview = app.review.collections && app.browse.library_filter().is_none();
    if !overview && app.browse.library_filter().is_none() {
        app.review.cards.opened = false;
    }
    if app.assets.is_empty() && !overview {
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
    if overview {
        let mut collections = tiles::collections(&visible, &app.imports);
        albums::extend(app, &visible, &mut collections);
        if !collections.is_empty() {
            spill(ui, |ui| cards::overviews(app, ui, &collections));
            return;
        }
    }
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
    let sections = app.group_sections(&visible);
    spill(ui, |ui| tiles::gallery(app, ui, &sections));
    app.review.grid.shown = sections;
}

/// The gallery focuses and scrolls to the cursor when it comes back from a
/// photo, however the photo was left.
pub(crate) fn note_photo(app: &mut RpeApp) {
    app.review.grid.in_photo = true;
}

/// A collection overview shows no photos, so a key there must not rate the
/// hidden cursor photo.
pub(crate) fn marks_blocked(app: &RpeApp) -> bool {
    app.review.collections
        && app.browse.library_filter().is_none()
        && app.session.selection_len() == 0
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
                app.review.cards = Default::default();
                app.review.pair = None;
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
        (Module::Library, Side::Add) => albums::add_panel(app, ui),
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
        (Module::Develop, Side::Left) => strips::info(app, ui),
        (Module::Develop, Side::Masks | Side::Versions) => strips::show(app, side, ui),
        (Module::Develop, Side::Bottom) => filmstrip::filmstrip(app, ui),
        _ => {}
    }
}

fn properties(app: &mut RpeApp, ui: &mut egui::Ui) {
    let n = selected(app);
    select::compare_button(app, ui);
    let photo = cursor::photo(app);
    match photo.and_then(|id| app.asset(id)) {
        Some(a) => {
            let suffix = match n {
                0 | 1 => String::new(),
                2 => " & 1 other".into(),
                _ => format!(" & {} others", n - 1),
            };
            ui.add(egui::Label::new(format!("{}{suffix}", a.display_name())).truncate())
                .on_hover_text(match n {
                    0 => "Nothing selected. Changes apply to this photo.".into(),
                    _ => format!("{n} selected"),
                });
        }
        None => {
            ui.label("No photos selected");
        }
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(photo.is_some(), egui::Button::new("Open photo(s)"))
            .clicked()
        {
            app.session.set_primary(photo);
            app.session.enter_module(Module::Develop);
            close(ui.ctx());
        }
        if ui.button("Select all").clicked() {
            app.session.select_all(&app.selection_order());
        }
        if ui
            .add_enabled(!app.cull_targets().is_empty(), egui::Button::new("Export…"))
            .clicked()
        {
            app.open_export_dialog();
            close(ui.ctx());
        }
        if crate::denoise_selection::button(app, ui) {
            close(ui.ctx());
        }
    });
    ui.separator();
    if photo.is_some() {
        ui.scope(|ui| review::marks(app, ui));
        strips::details(app, ui);
    }
    crate::v2::section(ui, "Tags", true, |ui| app.library_metadata_panel(ui));
    crate::v2::section(ui, "Manage tags", false, |ui| tags::show(app, ui));
}

fn spill(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
    let outer = ui.clip_rect();
    let inner = if ui.max_rect().top() > outer.top() + 24. {
        crate::v2_glass::inset(outer, true).intersect(ui.max_rect())
    } else {
        ui.max_rect()
    };
    let rect = egui::Rect::from_min_max(
        egui::pos2(inner.left(), outer.top()),
        egui::pos2(inner.right(), outer.bottom()),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let gap = (inner.top() - outer.top()).max(0.);
    child.data_mut(|d| d.insert_temp(egui::Id::new("gallery padding"), gap));
    draw(&mut child);
}

// Only cover content that actually scrolled into the margin. Fade into the
// workspace color, since the glass panel color leaves a visible band on it.
pub(crate) fn fade_edges(ui: &egui::Ui, outer: egui::Rect, gap: f32, height: f32) {
    if gap < 1. {
        return;
    }
    let inner = outer.shrink2(egui::vec2(0., gap));
    let content = egui::Rect::from_min_size(
        ui.max_rect().min + egui::vec2(0., gap),
        egui::vec2(ui.available_width(), height),
    );
    let table = crate::v2::workspace_frame(ui.ctx()).fill;
    for (occupied, points) in [
        (content.top() < inner.top(), [outer.top(), inner.top()]),
        (
            content.bottom() > inner.bottom(),
            [outer.bottom(), inner.bottom()],
        ),
    ] {
        if !occupied {
            continue;
        }
        let mut mesh = egui::Mesh::default();
        for (at, color) in [
            points[0],
            egui::lerp(points[0]..=points[1], 0.55),
            points[1],
        ]
        .into_iter()
        .zip([
            table,
            table.gamma_multiply(0.84),
            egui::Color32::TRANSPARENT,
        ]) {
            for x in [content.left(), content.right()] {
                mesh.colored_vertex(egui::pos2(x, at), color);
            }
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(2, 1, 3);
        mesh.add_triangle(2, 3, 4);
        mesh.add_triangle(4, 3, 5);
        ui.painter_at(content).add(mesh);
    }
}

// A bulk action in a filtered view must never include hidden photos.
pub(super) fn keep_visible(app: &mut RpeApp) {
    let visible: std::collections::HashSet<_> = app.visible_asset_ids().into_iter().collect();
    let ids: Vec<_> = app
        .session
        .selection()
        .iter()
        .copied()
        .filter(|id| visible.contains(id))
        .collect();
    if ids.len() != app.session.selection_len() {
        // The gallery finds the nearest survivor for a hidden cursor itself.
        let cursor = app.session.cursor();
        app.session.select(ids);
        app.session.set_cursor(cursor);
    }
}

#[cfg(test)]
#[path = "v2_library_tests.rs"]
mod tests;
