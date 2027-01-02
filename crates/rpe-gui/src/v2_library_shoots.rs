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
    if !rpe_catalog::organization::available(&app.session.catalog).unwrap_or(false) {
        return;
    }
    let group = if rpe_catalog::organization::needs_upgrade(&app.session.catalog).unwrap_or(true) {
        ui.menu_button("Group into shoots by capture time", |ui| {
            ui.set_max_width(260.);
            ui.label(concat!(
                env!("RPE_BRAND_DISPLAY_NAME"),
                " will back up and upgrade this catalog. Earlier versions can only open the backup."
            ));
            ui.button("Upgrade and group photos").clicked()
        })
        .inner
        .unwrap_or_default()
    } else {
        ui.button("Group into shoots by capture time")
            .on_hover_text("Start a new shoot after a gap longer than two hours.")
            .clicked()
    };
    if group {
        let result = shoots::group(&app.session.catalog, targets).map(|n| {
            format!("Grouped {n} photos. Skipped photos already grouped or missing a capture time.")
        });
        finish(app, ui, result);
    }
    if let Ok(settings) = rpe_catalog::organization::Organization::load(&app.session.catalog) {
        if settings.managed {
            ui.menu_button("Move into managed folders…",|ui|{
                ui.set_max_width(300.);
                ui.label(format!("Move {} selected photos and matching XMP files to dated folders under {} on this drive. Other catalogs may lose track of them.",targets.len(),settings.destination().display()));
                if ui.add(crate::v2::destructive_button(ui,"Move originals")).clicked(){
                    let files=targets.iter().filter_map(|&id|Some((id,app.asset(id)?.path.clone()))).collect();
                    ui.close();
                    app.status.clear();
                    crate::rename_flow::organize(app,settings.root,files);
                }
            });
        }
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
        .on_hover_text("Start a new shoot with this photo and later captures.")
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
