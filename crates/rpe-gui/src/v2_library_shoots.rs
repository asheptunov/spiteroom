use super::*;
use egui::Ui;
use rpe_catalog::shoots;

pub(crate) fn sidebar(app: &mut RpeApp, ui: &mut Ui) {
    let albums = &app.catalog_flow.albums;
    if albums.shoots.is_empty() {
        return;
    }
    let mut selected = None;
    let current = match app.browse.library_filter() {
        Some(LibraryFilter::Album { collection, .. }) => *collection,
        _ => None,
    };
    ui.collapsing("Shoots", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("shoots")
            .max_height(190.)
            .show(ui, |ui| {
                for &id in albums.shoots.iter().rev() {
                    let (name, ids) = &albums.groups[&id];
                    let label = format!("{name} ({})", ids.len());
                    if ui.selectable_label(current == Some(id), label).clicked() {
                        selected = Some(LibraryFilter::Album {
                            collection: Some(id),
                            name: name.clone(),
                            ids: ids.clone(),
                        });
                    }
                }
            });
    });
    if let Some(filter) = selected {
        app.set_library_filter(Some(filter));
    }
}
fn finish(app: &mut RpeApp, ui: &mut Ui, result: rpe_catalog::Result<String>) {
    ui.close();
    match result {
        Ok(message) => {
            app.status = message;
            albums::refresh(app);
        }
        Err(e) => app.status = format!("Could not update shoots. {e}"),
    }
}

pub(crate) fn photos(app: &mut RpeApp, ui: &mut Ui, targets: &[AssetId]) {
    let group = if rpe_catalog::organization::needs_upgrade(&app.session.catalog).unwrap_or(true) {
        ui.menu_button("Group into shoots by date",|ui|{
            ui.set_max_width(260.);
            ui.label("Spiteroom will back up this catalog and upgrade it. Spiteroom 0.6 can only open the backup.");
            ui.button("Upgrade and group photos").clicked()
        }).inner.unwrap_or_default()
    } else {
        ui.button("Group into shoots by date")
            .on_hover_text("Group selected photos with a capture date in Library collections.")
            .clicked()
    };
    if group {
        let result = shoots::group(&app.session.catalog, targets).map(|n| {
            format!("Grouped {n} photos. Skipped photos already grouped or missing a capture time.")
        });
        finish(app, ui, result);
    }
    let [first] = targets else { return };
    let groups = &app.catalog_flow.albums;
    let Some(&source) = groups
        .shoots
        .iter()
        .find(|id| groups.groups[id].1.contains(first))
    else {
        return;
    };
    if ui
        .button("Split shoot here")
        .on_hover_text("Start a new shoot at this capture time within the same day.")
        .clicked()
    {
        let result =
            shoots::split(&app.session.catalog, source, *first).map(|_| "Shoot split.".into());
        finish(app, ui, result);
    }
}
pub(super) fn card(app: &mut RpeApp, ui: &mut Ui, source: i64) {
    let groups = &app.catalog_flow.albums;
    if !groups.shoots.contains(&source) || groups.shoots.len() < 2 {
        return;
    }
    let mut target = None;
    ui.menu_button("Merge shoot into", |ui| {
        egui::ScrollArea::vertical()
            .max_height(240.)
            .show(ui, |ui| {
                for &id in &groups.shoots {
                    if id != source && ui.button(&groups.groups[&id].0).clicked() {
                        target = Some(id);
                    }
                }
            });
    });
    if let Some(id) = target {
        let result =
            shoots::merge(&app.session.catalog, source, id).map(|_| "Shoots merged.".into());
        finish(app, ui, result);
    }
}
