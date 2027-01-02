#![allow(dead_code)]
#[path = "../src/gallery_organization.rs"]
mod organization;
#[path = "../src/gallery_scopes.rs"]
mod scopes;
#[path = "../src/gallery_selection.rs"]
mod selection;
// The organization dialog uses the shared tablet surface. Keep this host test
// independent of the renderer by substituting only its frame styling.
mod tablet {
    pub fn dialog(id: &'static str, _ctx: &eframe::egui::Context) -> eframe::egui::Modal {
        eframe::egui::Modal::new(eframe::egui::Id::new(id))
    }
}

use rpe_catalog::{
    collections, import_files, Catalog, Filter, FolderFilter, ImportFilter, ImportOptions,
    QuerySpec,
};
use scopes::{Scope, ScopeIndex};
use std::{collections::HashSet, path::Path};

fn import(catalog: &Catalog, path: &Path, value: u16) -> (i64, i64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let raw = rpe_core::test_support::mosaic_dng(32, 16, &vec![value; 32 * 16]);
    std::fs::write(path, raw).unwrap();
    let report = import_files(catalog, &[path.to_owned()], ImportOptions::default()).unwrap();
    assert_eq!(report.imported.len(), 1, "{report:?}");
    (report.imported[0], report.import_id.unwrap())
}

#[test]
fn scopes_use_catalog_paths_and_membership_and_preserve_schema() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("library.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let original_format = rpe_catalog::peek(&db).unwrap().schema_version;
    let folder = temp.path().join("A");
    let a_path = folder.join("a.dng");
    let b_path = folder.join("nested/b.dng");
    let c_path = temp.path().join("AB/c.dng");
    let (a, first_import) = import(&catalog, &a_path, 7000);
    let (b, _) = import(&catalog, &b_path, 8000);
    let (c, _) = import(&catalog, &c_path, 9000);
    for id in [a, c] {
        catalog.set_rating(id, 4).unwrap();
        catalog.set_flag(id, rpe_catalog::Flag::Pick).unwrap();
        catalog.set_label(id, rpe_catalog::ColorLabel::Red).unwrap();
        catalog.add_tag(id, "Travel").unwrap();
    }
    let album = collections::create(&catalog, "Favorites", &[a, b]).unwrap();
    let empty = collections::create(&catalog, "Empty", &[]).unwrap();
    collections::alias(&catalog, &format!("Known({first_import})"), "First trip").unwrap();
    let folder_scope = Scope::Folder(FolderFilter::Known(folder.clone()));
    let idx = ScopeIndex::load(&catalog).unwrap();
    assert_eq!(idx.ids(&folder_scope, false), HashSet::from([a, b]));
    assert_eq!(
        idx.ids(&Scope::Import(ImportFilter::Known(first_import)), false),
        HashSet::from([a])
    );
    assert_eq!(
        idx.label(&Scope::Import(ImportFilter::Known(first_import))),
        "First trip"
    );
    assert_eq!(idx.ids(&Scope::Album(album), false), HashSet::from([a, b]));
    assert!(idx.ids(&Scope::Album(empty), false).is_empty());
    let mut photos = catalog
        .query_photo_summaries(&QuerySpec {
            filter: Filter {
                min_rating: Some(4),
                flag: Some(rpe_catalog::Flag::Pick),
                label: Some(rpe_catalog::ColorLabel::Red),
                tag: Some("travel".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
    assert_eq!(idx.filter(&folder_scope, &mut photos), 2);
    assert_eq!(photos.iter().map(|p| p.id).collect::<Vec<_>>(), vec![a]);
    assert_eq!(
        rpe_catalog::folder_tree(&catalog.all_assets().unwrap()),
        idx.folders
    );
    collections::add(&catalog, album, &[c]).unwrap();
    collections::remove(&catalog, album, &[b]).unwrap();
    collections::rename(&catalog, album, "Trip").unwrap();
    rpe_catalog::batch::tags(&catalog, &[a, c], "Travel", true).unwrap();
    rpe_catalog::batch::tags(&catalog, &[c], "Travel", false).unwrap();
    assert_eq!(catalog.tags_for(a).unwrap(), vec!["Travel"]);
    assert!(catalog.tags_for(c).unwrap().is_empty());
    catalog.hide_assets(&[a, b]).unwrap();
    let hidden = ScopeIndex::load(&catalog).unwrap();
    assert!(hidden.ids(&folder_scope, false).is_empty());
    assert_eq!(hidden.ids(&folder_scope, true), HashSet::from([a, b]));
    assert_eq!(hidden.ids(&Scope::Album(album), false), HashSet::from([c]));
    assert_eq!(
        rpe_catalog::folder_tree(&catalog.hidden_assets().unwrap()),
        hidden.hidden_folders
    );
    catalog.unhide_assets(&[a, b]).unwrap();
    let renamed_path = temp.path().join("moved/a.dng");
    std::fs::create_dir_all(renamed_path.parent().unwrap()).unwrap();
    std::fs::rename(&a_path, &renamed_path).unwrap();
    catalog.relink_path(a, &renamed_path).unwrap();
    drop(catalog);
    let catalog = Catalog::open(&db).unwrap();
    let reopened = ScopeIndex::load(&catalog).unwrap();
    assert_eq!(reopened.ids(&folder_scope, false), HashSet::from([b]));
    assert_eq!(
        reopened.ids(&Scope::Album(album), false),
        HashSet::from([a, c])
    );
    assert_eq!(reopened.label(&Scope::Album(album)), "Trip");
    assert!(renamed_path.exists() && b_path.exists() && c_path.exists());
    assert_eq!(
        rpe_catalog::peek(&db).unwrap().schema_version,
        original_format
    );
}

#[test]
fn organization_controls_render_on_narrow_and_wide_layouts() {
    let catalog = Catalog::open_in_memory().unwrap();
    let album = collections::create(&catalog, "New Album", &[]).unwrap();
    let mut org = organization::Organization::default();
    org.reload(&catalog).unwrap();
    org.scope = Scope::Album(album);
    let selection = selection::Selection::default();
    let ctx = eframe::egui::Context::default();
    for width in [320.0, 768.0, 1194.0] {
        let input = eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(width, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            let change = org.show(ui, &catalog, &selection).unwrap();
            assert!(!change.scope && !change.contents);
        });
    }
}

#[test]
fn album_dialog_creates_and_reopens_selected_members() {
    use eframe::egui::{self, Event, Id, Modifiers, PointerButton, Pos2, RawInput};
    let temp = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let (a, _) = import(&catalog, &temp.path().join("a.dng"), 7000);
    let mut org = organization::Organization::default();
    org.reload(&catalog).unwrap();
    let mut selection = selection::Selection::default();
    selection.enter();
    selection.toggle(a);
    let ctx = egui::Context::default();
    let mut draw = |events: Vec<Event>| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(768.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    org.show(ui, &catalog, &selection).unwrap();
                });
            },
        )
    };
    fn center(output: &egui::FullOutput, label: &str) -> Pos2 {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing control {label}"))
    }
    fn click(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    }
    let initial = draw(vec![]);
    draw(click(center(&initial, "New album")));
    draw(vec![]);
    assert!(ctx.memory(|memory| memory.has_focus(Id::new("gallery-album-name"))));
    let dialog = draw(vec![Event::Text("Selected photos".into())]);
    draw(click(center(&dialog, "Create")));
    let after = draw(vec![]);
    assert!(after.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Library · Selected photos")));
    let Scope::Album(id) = org.scope else {
        panic!("album did not open");
    };
    assert_eq!(org.index.ids(&org.scope, false), HashSet::from([a]));
    assert_eq!(
        collections::list(&catalog).unwrap().groups[&id].0,
        "Selected photos"
    );
}

#[test]
fn folder_picker_hide_confirmation_and_undo() {
    use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput};
    let temp = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let folder = temp.path().join("Travel");
    let (id, _) = import(&catalog, &folder.join("a.dng"), 7000);
    catalog.relink_path(id, Path::new("/Travel/a.dng")).unwrap();
    let mut org = organization::Organization::default();
    org.reload(&catalog).unwrap();
    let selection = selection::Selection::default();
    let ctx = egui::Context::default();
    let mut draw = |events: Vec<Event>| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(768.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    org.show(ui, &catalog, &selection).unwrap();
                });
            },
        )
    };
    fn click(output: &egui::FullOutput, matched: impl Fn(&str) -> bool) -> Vec<Event> {
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if matched(&text.galley.job.text) => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| {
                panic!(
                    "control in rendered Gallery: {:?}",
                    output
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) => Some(&text.galley.job.text),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                )
            });
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    }
    let output = draw(vec![]);
    draw(click(&output, |label| label == "Library · All photos"));
    let picker = draw(vec![]);
    draw(click(&picker, |label| label.ends_with("/Travel (1)")));
    let folder_view = draw(vec![]);
    draw(click(&folder_view, |label| label == "Hide folder"));
    let confirm = draw(vec![]);
    draw(click(&confirm, |label| label == "Cancel"));
    assert!(!catalog.get(id).unwrap().unwrap().hidden);
    let folder_view = draw(vec![]);
    draw(click(&folder_view, |label| label == "Hide folder"));
    let confirm = draw(vec![]);
    draw(click(&confirm, |label| label == "Hide"));
    assert!(catalog.get(id).unwrap().unwrap().hidden);
    let after = draw(vec![]);
    draw(click(&after, |label| label == "Undo hide"));
    assert!(!catalog.get(id).unwrap().unwrap().hidden);
    assert!(folder.join("a.dng").exists());
}

#[test]
fn duplicate_folder_suffixes_distinguish_visible_and_hidden_paths() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let (a, _) = import(&catalog, &temp.path().join("a/Trip/RAW/a.dng"), 7000);
    let (b, _) = import(&catalog, &temp.path().join("b/Trip/RAW/b.dng"), 8000);
    catalog.hide_assets(&[b]).unwrap();
    let index = ScopeIndex::load(&catalog).unwrap();
    let folder_a = index
        .folders
        .iter()
        .find(|node| node.path.as_deref() == Some(temp.path().join("a/Trip/RAW").as_path()))
        .unwrap();
    let folder_b = index
        .hidden_folders
        .iter()
        .find(|node| node.path.as_deref() == Some(temp.path().join("b/Trip/RAW").as_path()))
        .unwrap();
    assert_ne!(index.folder_label(folder_a), index.folder_label(folder_b));
    assert!(index.folder_label(folder_a).ends_with("a/Trip/RAW"));
    assert!(index.folder_label(folder_b).ends_with("b/Trip/RAW"));
    assert!(!index.has_writable_album());
    let album = collections::create(&catalog, "Album", &[a, b]).unwrap();
    let index = ScopeIndex::load(&catalog).unwrap();
    assert!(index.has_writable_album());
    assert_eq!(index.album_count(album), 1);
}

#[test]
fn catalog_tag_management_confirms_global_rename_merge_and_delete() {
    use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput};
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("library.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let (a, _) = import(&catalog, &temp.path().join("a.dng"), 7000);
    let (b, _) = import(&catalog, &temp.path().join("b.dng"), 8000);
    catalog.add_tag(a, "Old").unwrap();
    catalog.add_tag(b, "Old").unwrap();
    catalog.add_tag(b, "Target").unwrap();
    let mut org = organization::Organization::default();
    org.reload(&catalog).unwrap();
    let selection = selection::Selection::default();
    let ctx = egui::Context::default();
    let mut draw = |events: Vec<Event>| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(390., 760.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    org.show(ui, &catalog, &selection).unwrap();
                });
            },
        )
    };
    fn tap(draw: &mut impl FnMut(Vec<Event>) -> egui::FullOutput, label: &str) {
        draw(vec![]);
        let output = draw(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    let center = text.visual_bounding_rect().center();
                    shape.clip_rect.contains(center).then_some(center)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        let event = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(vec![Event::PointerMoved(pos), event(true)]);
        draw(vec![event(false)]);
        draw(vec![]);
    }
    tap(&mut draw, "Manage tags");
    tap(&mut draw, "Rename");
    tap(&mut draw, "Cancel");
    assert_eq!(catalog.tags_for(a).unwrap(), ["Old"]);
    tap(&mut draw, "Rename");
    draw(vec![
        Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        },
        Event::Text("Target".into()),
    ]);
    tap(&mut draw, "Rename");
    assert_eq!(catalog.tags_for(a).unwrap(), ["Target"]);
    assert_eq!(catalog.tags_for(b).unwrap(), ["Target"]);
    tap(&mut draw, "Delete");
    tap(&mut draw, "Cancel");
    assert_eq!(catalog.tags_for(a).unwrap(), ["Target"]);
    tap(&mut draw, "Delete");
    tap(&mut draw, "Delete tag");
    assert!(catalog.list_tags().unwrap().is_empty());
    drop(draw);
    drop(catalog);
    let reopened = Catalog::open(&db).unwrap();
    assert!(reopened.tags_for(a).unwrap().is_empty());
    assert!(reopened.tags_for(b).unwrap().is_empty());
    assert!(temp.path().join("a.dng").exists());
    assert!(temp.path().join("b.dng").exists());
}
