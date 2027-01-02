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
    catalog.set_rating(a, 4).unwrap();
    catalog.set_rating(c, 4).unwrap();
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
