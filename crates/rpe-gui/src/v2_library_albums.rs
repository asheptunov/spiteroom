//! The catalog owns collections. Old preferences are read only for migration.
use super::*;
use egui::{Context, Ui};
use rpe_catalog::collections as db;
use std::collections::BTreeMap;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Key {
    Import(ImportFilter),
    Album(i64),
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Albums {
    aliases: BTreeMap<String, String>,
    groups: Vec<(String, BTreeMap<i64, PathBuf>)>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}
pub(super) enum Dialog {
    Name(Option<Key>, String, Vec<i64>),
    Choose(Vec<i64>),
}
pub(crate) fn initialize(app: &mut RpeApp) {
    let Some(path) = app.session.catalog.path() else {
        return;
    };
    let existing = &app.catalog_flow.albums;
    if !existing.groups.is_empty() || !existing.aliases.is_empty() {
        return;
    }
    let extra = &app.settings_flow.settings.extra;
    // Older Windows builds could save mixed separators. Path equality
    // handles these without matching unrelated catalogs by basename.
    let entry = extra
        .get(&format!("collections.v1.{}", path.display()))
        .or_else(|| {
            extra.iter().find_map(|(key, value)| {
                let saved = Path::new(key.strip_prefix("collections.v1.")?);
                (saved == path).then_some(value)
            })
        });
    let Some(value) = entry else { return };
    let Ok(old) = serde_json::from_value::<Albums>(value.clone()) else {
        app.status =
            "Could not read previous collections. Your saved preferences are unchanged.".into();
        return;
    };
    match db::migrate(&app.session.catalog, &old.groups, &old.aliases) {
        Ok(n) => {
            // Schema upgrades take a safety copy before loading the user's
            // preferences. Ensure the first portable copy includes their groups.
            if (!old.groups.is_empty() || !old.aliases.is_empty())
                && crate::catalog_lifecycle::schedule::backups_enabled(
                    &app.settings_flow.settings,
                    path,
                )
            {
                if let Err(error) = app
                    .session
                    .catalog
                    .backup(rpe_catalog::BackupReason::Scheduled)
                {
                    app.status =
                        format!("Collections imported. Could not back up the catalog. {error}");
                }
            }
            refresh(app);
            if n > 0 {
                app.status = format!(
                    "Skipped {n} unmatched collection entries. Previous preferences are unchanged."
                );
            }
        }
        Err(e) => app.status = format!("Could not import collections. {e}"),
    }
}
pub(crate) fn refresh(app: &mut RpeApp) {
    match db::list(&app.session.catalog) {
        Ok(data) => {
            app.catalog_flow.albums = data;
            resolve_filter(app);
        }
        Err(e) => app.status = format!("Could not load collections. {e}"),
    }
}
// Persist only collection identity. Old saved views used a name and a stale list of IDs.
pub(crate) fn resolve_filter(app: &mut RpeApp) {
    let Some(LibraryFilter::Album {
        collection, name, ..
    }) = app.browse.library_filter()
    else {
        return;
    };
    let groups = &app.catalog_flow.albums.groups;
    let found = match collection {
        Some(id) => groups.get_key_value(id),
        None => groups.iter().find(|(_, (n, _))| n == name),
    };
    app.browse
        .set_library_filter(found.map(|(&id, (n, items))| LibraryFilter::Album {
            collection: Some(id),
            name: n.clone(),
            ids: items.clone(),
        }));
}
fn save(app: &mut RpeApp, result: rpe_catalog::Result<()>) -> bool {
    if let Err(e) = result {
        app.status = format!("Could not save collection. {e}");
        return false;
    }
    refresh(app);
    true
}
fn source(f: ImportFilter) -> String {
    match f {
        ImportFilter::Known(id) => format!("Known({id})"),
        ImportFilter::Untracked => "Untracked".into(),
    }
}
pub(super) fn alias(app: &RpeApp, filter: ImportFilter) -> Option<String> {
    app.catalog_flow
        .albums
        .aliases
        .get(&source(filter))
        .cloned()
}
pub(super) fn extend(app: &RpeApp, visible: &[&Asset], groups: &mut Vec<tiles::Collection>) {
    let all = &app.catalog_flow.albums;
    for group in groups.iter_mut() {
        if let Key::Import(f) = group.filter {
            if let Some(name) = all.aliases.get(&source(f)) {
                group.name = name.clone();
            }
        }
    }
    let positions: std::collections::HashMap<_, _> =
        visible.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
    let custom = all
        .groups
        .iter()
        .map(|(&i, (name, items))| tiles::Collection {
            filter: Key::Album(i),
            name: name.clone(),
            ids: {
                let mut ordered: Vec<_> = items
                    .iter()
                    .filter_map(|&id| Some((*positions.get(&id)?, id)))
                    .collect();
                ordered.sort_unstable();
                ordered.into_iter().map(|(_, id)| id).collect()
            },
        });
    groups.splice(0..0, custom);
}
pub(super) fn open(app: &mut RpeApp, g: &tiles::Collection) {
    let filter = match g.filter {
        Key::Import(f) => LibraryFilter::Import(f),
        Key::Album(i) => {
            let all = &app.catalog_flow.albums;
            let Some((name, members)) = all.groups.get(&i) else {
                return;
            };
            let ids = members.clone();
            LibraryFilter::Album {
                collection: Some(i),
                name: name.clone(),
                ids,
            }
        }
    };
    app.set_library_filter(Some(filter));
}
pub(super) fn background_menu(app: &mut RpeApp, ui: &mut Ui) {
    crate::v2::menu(ui);
    if ui.button("Import photos…").clicked() {
        app.open_import_overlay();
        ui.close();
    }
    if ui.button("New collection…").clicked() {
        app.review.add = Some(Dialog::Name(None, String::new(), vec![]));
        ui.close();
    }
    if ui.button("Select all").clicked() {
        app.session.select_all(&app.selection_order());
        ui.close();
    }
}
pub(crate) fn menu(app: &mut RpeApp, ui: &mut Ui, targets: &[AssetId]) {
    if ui.button("Add to collection…").clicked() {
        app.review.add = Some(Dialog::Choose(targets.to_vec()));
        ui.close();
    }
    ui.menu_button("Add tag", |ui| {
        let id = ui.id().with(targets);
        let mut name = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
        ui.add(crate::v2::field(&mut name).hint_text("New tag"));
        ui.data_mut(|d| d.insert_temp(id, name.clone()));
        let mut chosen = ui
            .add_enabled(!name.trim().is_empty(), egui::Button::new("Add tag"))
            .clicked()
            .then_some(name);
        egui::ScrollArea::vertical()
            .max_height(240.)
            .show(ui, |ui| {
                for tag in app.distinct_tags() {
                    if ui.button(&tag).clicked() {
                        chosen = Some(tag);
                    }
                }
            });
        if let Some(tag) = chosen {
            if let Some(tag) = app.canonical_tag(&tag) {
                let before = targets
                    .iter()
                    .filter_map(|&id| Some((id, app.asset(id)?.cull.clone())))
                    .collect();
                crate::bulk::save(app, |app| {
                    for &id in targets {
                        match app.session.catalog.add_tag(id, &tag) {
                            Ok(()) => app.resync_tags(id),
                            Err(e) => app.status = e.to_string(),
                        }
                    }
                });
                if app.session.module() == Module::Library {
                    record(app, before);
                }
                ui.data_mut(|d| d.remove::<String>(id));
                ui.close();
            }
        }
    });
}
pub(super) fn add_panel(app: &mut RpeApp, ui: &mut Ui) {
    if ui.button("Import photos…").clicked() {
        crate::v2_glass::dismiss(ui.ctx(), Side::Add);
        app.open_import_overlay();
    }
    if ui.button("New collection…").clicked() {
        app.review.add = Some(Dialog::Name(None, String::new(), Vec::new()));
    }
    if !app.session.selection().is_empty()
        && ui
            .button("Add to collection…")
            .on_hover_text("Add selected photos to a collection")
            .clicked()
    {
        app.review.add = Some(Dialog::Choose(app.session.selection().to_vec()));
    }
    if ui.button("New catalog…").clicked() {
        app.catalog_flow.request =
            platform::pick_catalog(true).map(crate::catalog_flow::CatalogRequest::New);
    }
}

pub(crate) fn dialog(app: &mut RpeApp, ctx: &Context) {
    let Some(mut edit) = app.review.add.take() else {
        return;
    };
    let mut next = None;
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::new("organize photos")).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 72.).clamp(180., 360.));
        ui.horizontal(|ui| {
            ui.heading(match edit {
                Dialog::Choose(_) => "Add to collection",
                Dialog::Name(Some(_), ..) => "Rename collection",
                _ => "New collection",
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = crate::v2::icon(ui, "Close", "close").clicked();
            });
        });
        match &mut edit {
            Dialog::Choose(ids) => {
                let albums = &app.catalog_flow.albums;
                if ui.button("New collection…").clicked() {
                    next = Some(Dialog::Name(None, String::new(), ids.clone()));
                }
                let mut changed = None;
                egui::ScrollArea::vertical()
                    .max_height(260.)
                    .show(ui, |ui| {
                        for (&id, (name, _)) in &albums.groups {
                            if ui.button(name.as_str()).clicked() {
                                changed = Some(id);
                            }
                        }
                    });
                if let Some(id) = changed {
                    let added: Vec<_> = albums
                        .groups
                        .get(&id)
                        .map(|(_, members)| {
                            ids.iter()
                                .copied()
                                .filter(|i| !members.contains(i))
                                .collect()
                        })
                        .unwrap_or_default();
                    let result = db::add(&app.session.catalog, id, ids);
                    close = save(app, result);
                    if close && app.session.module() == Module::Library {
                        record_collection(app, id, added);
                    }
                }
            }
            Dialog::Name(target, name, ids) => {
                ui.add(
                    crate::v2::field(name)
                        .hint_text("Collection name")
                        .desired_width(f32::INFINITY),
                );
                let albums = &app.catalog_flow.albums;
                let clean = name.trim();
                let duplicate = albums.groups.iter().any(|(&i, (n, _))| {
                    Some(Key::Album(i)) != *target && n.eq_ignore_ascii_case(clean)
                });
                if duplicate {
                    ui.weak("Choose a different name.");
                }
                if ui
                    .add_enabled(
                        !clean.is_empty() && !duplicate,
                        egui::Button::new(if target.is_some() { "Rename" } else { "Create" }),
                    )
                    .clicked()
                {
                    let catalog = &app.session.catalog;
                    let result = match target {
                        Some(Key::Import(f)) => db::alias(catalog, &source(*f), clean),
                        Some(Key::Album(i)) => db::rename(catalog, *i, clean),
                        None => db::create(catalog, clean, ids).map(|_| ()),
                    };
                    close = save(app, result);
                    if close && target.is_none() && app.session.module() == Module::Library {
                        app.review.collections = true;
                        app.set_library_filter(None);
                    }
                }
            }
        }
    });
    if !close && !modal.should_close() {
        app.review.add = Some(next.unwrap_or(edit));
    }
}
#[test]
fn membership_comes_from_catalog() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(3);
    db::create(&app.session.catalog, "Birds", &ids[..2]).unwrap();
    refresh(&mut app);
    let mut groups = Vec::new();
    extend(&app, &app.visible_assets_ordered(), &mut groups);
    open(&mut app, &groups[0]);
    assert_eq!(app.visible_asset_ids().len(), 2);
    db::add(&app.session.catalog, 1, &ids[2..]).unwrap();
    refresh(&mut app);
    assert_eq!(app.visible_asset_ids().len(), 3);
}

#[test]
fn upgrades_previous_preferences_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.rpedb");
    let cat = Catalog::open(&path).unwrap();
    let photo = crate::smoke_helpers::fake_asset_n(1);
    let id = cat.insert_asset(&photo).unwrap();
    let mut app = RpeApp::new_with_settings_path(cat, Some(dir.path().join("local.json")));
    let key = format!(
        "collections.v1.{}",
        path.display().to_string().replace('\\', "/")
    );
    let old = serde_json::json!({"groups":[["Birds",{id.to_string():photo.path}]],"aliases":{"Untracked":"Old imports"}});
    app.settings_flow.settings.extra.insert(key, old);
    app.persist_settings().unwrap();
    drop(app);
    let app = RpeApp::new_with_settings_path(
        Catalog::open(&path).unwrap(),
        Some(dir.path().join("local.json")),
    );
    assert!(app.catalog_flow.albums.groups[&1].1.contains(&id));
    let backup = rpe_catalog::list_backups(&path).unwrap().remove(0);
    let copy = Catalog::open(&backup.path).unwrap();
    assert_eq!(db::list(&copy).unwrap(), app.catalog_flow.albums);
    drop(copy);
    db::rename(&app.session.catalog, 1, "Owls").unwrap();
    drop(app);
    let app = RpeApp::new_with_settings_path(
        Catalog::open(&path).unwrap(),
        Some(dir.path().join("fresh.json")),
    );
    assert_eq!(app.catalog_flow.albums.groups[&1].0, "Owls");
    assert_eq!(alias(&app, ImportFilter::Untracked).unwrap(), "Old imports");
}
