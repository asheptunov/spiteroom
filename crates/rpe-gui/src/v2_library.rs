//! The gallery and its four contextual surfaces. Import events are the
//! first collections: drill into one with the existing catalog filter.
use super::*;
use crate::v2_glass::{close, Side};
#[path = "v2_library_review.rs"]
mod review;
#[path = "v2_library_tiles.rs"]
mod tiles;
pub(crate) use review::{review_action, step, Review};

const LABELS: [(ColorLabel, &str); 6] = [
    (ColorLabel::Red, "Red"),
    (ColorLabel::Yellow, "Yellow"),
    (ColorLabel::Green, "Green"),
    (ColorLabel::Blue, "Blue"),
    (ColorLabel::Purple, "Purple"),
    (ColorLabel::None, "Unlabeled"),
];

pub(crate) fn title(app: &RpeApp, _ctx: &egui::Context) -> (String, String, bool) {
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
    if app.browse.library_filter().is_some() {
        app.set_library_filter(None);
    } else {
        app.review.collections = false;
    }
}

pub(crate) fn grid(app: &mut RpeApp, ui: &mut egui::Ui) {
    app.review.finish();
    app.thumbs.pump(ui.ctx());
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
        tiles::overviews(app, ui, &collections);
    } else {
        let sections = app.group_sections(&visible);
        tiles::gallery(app, ui, &sections);
    }
}

pub(crate) fn panel(app: &mut RpeApp, side: Side, ui: &mut egui::Ui) {
    match (app.session.module(), side) {
        (Module::Library, Side::Left) => {
            ui.horizontal_wrapped(|ui| {
                for (collections, label) in [(false, "Library"), (true, "Collections")] {
                    if ui
                        .selectable_label(
                            app.review.collections == collections
                                && app.browse.library_filter().is_none(),
                            label,
                        )
                        .clicked()
                    {
                        app.set_library_filter(None);
                        app.review.collections = collections;
                        close(ui.ctx());
                    }
                }
            });
            ui.separator();
            if ui.button("Import photos…").clicked() {
                app.open_import_overlay();
                close(ui.ctx());
            }
            ui.separator();
            app.library_sidebar(ui);
        }
        (Module::Library, Side::Top) => filters(app, ui),
        (Module::Library, Side::Right) => properties(app, ui),
        (Module::Library, Side::Bottom) => {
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
        (Module::Develop, Side::Bottom) => review::evaluate(app, ui),
        _ => {}
    }
}

fn properties(app: &mut RpeApp, ui: &mut egui::Ui) {
    let n = app.session.selection_len();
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

fn toggle<T: PartialEq>(ui: &mut egui::Ui, value: &mut Option<T>, option: T, text: &str) {
    let on = value.as_ref() == Some(&option);
    if ui.selectable_label(on, text).clicked() {
        *value = (!on).then_some(option);
    }
}

fn filters(app: &mut RpeApp, ui: &mut egui::Ui) {
    let mut filter = app.browse.cull_filter().clone();
    let mut op = app.browse.rating_op();
    ui.horizontal_wrapped(|ui| {
        let stars = match filter.rating {
            Some(RatingFilter::AtLeast(n) | RatingFilter::Exactly(n) | RatingFilter::AtMost(n)) => {
                n
            }
            _ => 0,
        };
        if ui
            .button(op.describe())
            .on_hover_text("Change rating comparison")
            .clicked()
        {
            op = op.cycle();
            if stars > 0 {
                filter.rating = Some(op.apply(stars));
            }
        }
        for n in 1..=5 {
            toggle(ui, &mut filter.rating, op.apply(n), &format!("{n}★"));
        }
        toggle(ui, &mut filter.rating, RatingFilter::Unrated, "Unrated");
    });
    ui.horizontal_wrapped(|ui| {
        for (flag, label) in [
            (Flag::Pick, "Picked"),
            (Flag::Reject, "Rejected"),
            (Flag::Unflagged, "Unflagged"),
        ] {
            toggle(ui, &mut filter.flag, flag, label);
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (label, text) in LABELS {
            toggle(ui, &mut filter.label, label, text);
        }
    });
    let tags = app.distinct_tags();
    if !tags.is_empty() {
        egui::ComboBox::from_id_salt("v2-tags")
            .selected_text(filter.tag.as_deref().unwrap_or("All tags"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.tag, None, "All tags");
                for tag in tags {
                    toggle(ui, &mut filter.tag, tag.clone(), &tag);
                }
            });
    }
    if filter.is_active() && ui.button("Clear filters").clicked() {
        filter = CullFilter::default();
    }
    app.browse.set_rating_op(op);
    if filter != *app.browse.cull_filter() {
        app.set_cull_filter(filter);
    }
    ui.separator();
    app.sort_bar(ui);
    if !app.review.collections || app.browse.library_filter().is_some() {
        app.group_bar(ui);
    }
}

#[cfg(test)]
#[path = "v2_library_tests.rs"]
mod tests;
