//! Local collection preferences are scoped by catalog path. A membership has
//! to match both ID and source path before it can appear in another catalog.
use super::*;
use egui::{Context, Ui};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Key {
    Import(ImportFilter),
    Album(usize),
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Albums {
    aliases: BTreeMap<String, String>,
    groups: Vec<(String, BTreeMap<i64, PathBuf>)>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}
pub(super) enum Dialog {
    Add,
    Name(Option<Key>, String, Vec<i64>),
    Choose(Vec<i64>),
}
fn key(app: &RpeApp) -> String {
    format!(
        "collections.v1.{}",
        app.session
            .catalog
            .path()
            .unwrap_or(Path::new("memory"))
            .display()
    )
}
fn load(app: &RpeApp) -> Albums {
    app.settings_flow
        .settings
        .extra
        .get(&key(app))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}
fn save(app: &mut RpeApp, albums: &Albums) -> bool {
    let k = key(app);
    let Ok(value) = serde_json::to_value(albums) else {
        app.status = "Could not save collection paths".into();
        return false;
    };
    let old = app.settings_flow.settings.extra.insert(k.clone(), value);
    if let Err(e) = app.persist_settings() {
        let extra = &mut app.settings_flow.settings.extra;
        if let Some(old) = old {
            extra.insert(k, old);
        } else {
            extra.remove(&k);
        }
        app.status = e;
        return false;
    }
    true
}
pub(super) fn alias(app: &RpeApp, filter: ImportFilter) -> Option<String> {
    app.settings_flow
        .settings
        .extra
        .get(&key(app))?
        .get("aliases")?
        .get(format!("{filter:?}"))?
        .as_str()
        .map(String::from)
}
pub(super) fn extend(app: &RpeApp, visible: &[&Asset], groups: &mut Vec<tiles::Collection>) {
    let all = load(app);
    for group in groups.iter_mut() {
        if let Key::Import(f) = group.filter {
            if let Some(name) = all.aliases.get(&format!("{f:?}")) {
                group.name = name.clone();
            }
        }
    }
    let positions: std::collections::HashMap<_, _> = visible
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id, (i, &a.path)))
        .collect();
    let custom = all
        .groups
        .iter()
        .enumerate()
        .map(|(i, (name, items))| tiles::Collection {
            filter: Key::Album(i),
            name: name.clone(),
            ids: {
                let mut ordered: Vec<_> = items
                    .iter()
                    .filter_map(|(&id, path)| {
                        let &(position, source) = positions.get(&id)?;
                        (source == path).then_some((position, id))
                    })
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
            let all = load(app);
            let Some((name, members)) = all.groups.get(i) else {
                return;
            };
            let ids = members
                .iter()
                .filter_map(|(&id, path)| app.asset(id).filter(|a| a.path == *path).map(|_| id))
                .collect::<BTreeSet<_>>();
            LibraryFilter::Album {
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
                for &id in targets {
                    match app.session.catalog.add_tag(id, &tag) {
                        Ok(()) => app.resync_tags(id),
                        Err(e) => app.status = e.to_string(),
                    }
                }
                if app.session.module() == Module::Library {
                    record(app, before);
                }
                ui.data_mut(|d| d.remove::<String>(id));
                ui.close();
            }
        }
    });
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
                Dialog::Add => "Add",
                Dialog::Choose(_) => "Add to collection",
                Dialog::Name(Some(_), ..) => "Rename collection",
                _ => "New collection",
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = crate::v2::icon(ui, "Close", "close").clicked();
            });
        });
        match &mut edit {
            Dialog::Add => {
                if ui.button("Import photos…").clicked() {
                    app.open_import_overlay();
                    close = true;
                }
                if ui.button("New collection…").clicked() {
                    next = Some(Dialog::Name(None, String::new(), Vec::new()));
                }
                if !app.session.selection().is_empty()
                    && ui.button("Add selected photos to collection…").clicked()
                {
                    next = Some(Dialog::Choose(app.session.selection().to_vec()));
                }
            }
            Dialog::Choose(ids) => {
                let mut albums = load(app);
                if ui.button("New collection…").clicked() {
                    next = Some(Dialog::Name(None, String::new(), ids.clone()));
                }
                let mut changed = false;
                egui::ScrollArea::vertical()
                    .max_height(260.)
                    .show(ui, |ui| {
                        for (name, members) in &mut albums.groups {
                            if ui.button(name.as_str()).clicked() {
                                members.extend(paths(app, ids));
                                changed = true;
                            }
                        }
                    });
                if changed {
                    close = save(app, &albums);
                }
            }
            Dialog::Name(target, name, ids) => {
                ui.add(
                    crate::v2::field(name)
                        .hint_text("Collection name")
                        .desired_width(f32::INFINITY),
                );
                let mut albums = load(app);
                let clean = name.trim();
                let duplicate = albums.groups.iter().enumerate().any(|(i, (n, _))| {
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
                    match target {
                        Some(Key::Import(f)) => {
                            albums.aliases.insert(format!("{f:?}"), clean.into());
                        }
                        Some(Key::Album(i)) => {
                            if let Some((n, _)) = albums.groups.get_mut(*i) {
                                *n = clean.into();
                            }
                        }
                        None => albums.groups.push((clean.into(), paths(app, ids))),
                    }
                    close = save(app, &albums);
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
fn paths(app: &RpeApp, ids: &[AssetId]) -> BTreeMap<i64, PathBuf> {
    ids.iter()
        .filter_map(|id| Some((*id, app.asset(*id)?.path.clone())))
        .collect()
}
#[test]
fn membership_survives_settings_roundtrip() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(3);
    let dir = tempfile::tempdir().unwrap();
    app.settings_flow.settings_path = Some(dir.path().join("user.json"));
    let mut albums = Albums::default();
    albums.groups.push(("Birds".into(), paths(&app, &ids[..2])));
    assert!(save(&mut app, &albums));
    let mut groups = Vec::new();
    extend(&app, &app.visible_assets_ordered(), &mut groups);
    open(&mut app, &groups[0]);
    assert_eq!(app.visible_asset_ids().len(), 2);
}
