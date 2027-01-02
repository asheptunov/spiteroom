#[path = "../src/card_copy.rs"]
mod card_copy;
#[path = "../src/card_import.rs"]
mod card_import;
#[path = "../src/catalog_session.rs"]
mod catalog_session;
#[path = "../src/library_cull.rs"]
mod cull;
#[path = "../src/edit_history.rs"]
mod edit_history;
#[path = "../src/file_registry.rs"]
mod file_registry;
#[path = "../src/keyboard.rs"]
mod keyboard;
#[path = "../src/library_backup.rs"]
mod library_backup;
#[path = "../src/library_import_status.rs"]
mod library_import_status;
#[path = "../src/local_backup.rs"]
mod local_backup;
#[path = "../src/local_rename.rs"]
mod local_rename;
#[path = "../src/pending_journal.rs"]
mod pending_journal;
#[path = "../src/source_scan.rs"]
mod source_scan;
#[path = "../src/staged_drop.rs"]
mod staged_drop;

use catalog_session::{assets, catalog_path, reconcile, CatalogPhoto};
use edit_history::EditHistory;
use file_registry::{Grant, PhotoSource, Registry};
use rpe_catalog::{Catalog, ColorLabel, DevelopAction, Flag};
use spiteroom_ios_bridge::{resolver::ReadableLease, AccessError, Lifecycle, Provider, Request};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

struct Lease(PathBuf);
impl ReadableLease for Lease {
    fn path(&self) -> &Path {
        &self.0
    }
}
#[derive(Clone, Default)]
struct FakeProvider(BTreeMap<Vec<u8>, PathBuf>);
impl Provider for FakeProvider {
    type Lease = Lease;
    fn acquire(
        &self,
        bookmark: &[u8],
        relative: &Path,
        request: &Request,
    ) -> Result<Lease, AccessError> {
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        let path = self
            .0
            .get(bookmark)
            .ok_or(AccessError::Permission)?
            .join(relative);
        if !path.exists() {
            return Err(AccessError::Missing);
        }
        Ok(Lease(path))
    }
}

fn source(name: &str, bookmark: &[u8], hash: &str) -> PhotoSource {
    PhotoSource {
        grant: Arc::new(Grant {
            name: name.into(),
            bookmark: bookmark.to_vec(),
            folder: true,
            managed: false,
        }),
        relative: "fixture.dng".into(),
        hash: hash.into(),
    }
}
fn write_original(path: &Path, sample: u16) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let raw = rpe_core::test_support::mosaic_dng(32, 16, &vec![sample; 32 * 16]);
    std::fs::write(path, raw).unwrap();
}
fn request() -> Request {
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    lifecycle.request().unwrap()
}

#[test]
fn old_registry_imports_into_shared_catalog_then_rebinds_edits_and_culling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let registry_path = root.join("FilesLibrary.json");
    let db_path = catalog_path(&registry_path);
    let original = root.join("drive-a/fixture.dng");
    write_original(&original, 8000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let first = source("drive-a", b"one", &hash);
    let registry = Registry::load(&registry_path).unwrap();
    // Old app's registry shape: no catalog, no alternate bindings.
    registry.prepare(&registry_path, vec![first]).unwrap();
    Registry::commit(&registry_path).unwrap();
    let registry = Registry::load(&registry_path).unwrap();
    let catalog = Catalog::open(&db_path).unwrap();
    let first_provider = FakeProvider(BTreeMap::from([(
        b"one".to_vec(),
        original.parent().unwrap().into(),
    )]));
    assert!(reconcile(
        &catalog,
        &registry,
        &first_provider,
        &request(),
        &HashSet::new()
    )
    .unwrap()
    .is_empty());
    let photos = assets(&catalog).unwrap();
    assert_eq!(photos.len(), 1);
    let id = photos[0].id;
    let photo = catalog.get(id).unwrap().unwrap();
    assert_eq!(photo.path, original);
    let mut develop = photo.develop.clone();
    develop.exposure = 0.75;
    catalog
        .commit_develop(
            photo.versions.active_version_id,
            &develop,
            DevelopAction::Auto,
        )
        .unwrap();
    catalog.set_rating(id, 4).unwrap();
    catalog.set_flag(id, Flag::Pick).unwrap();
    catalog.set_label(id, ColorLabel::Green).unwrap();
    drop(catalog);
    let new_root = root.join("drive-b");
    std::fs::rename(original.parent().unwrap(), &new_root).unwrap();
    let renamed = new_root.join("renamed.dng");
    std::fs::rename(new_root.join("fixture.dng"), &renamed).unwrap();
    let mut selected_source = source("drive-b", b"two", &hash);
    selected_source.relative = "renamed.dng".into();
    let rebound = registry
        .prepare(&registry_path, vec![selected_source])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = Catalog::open(&db_path).unwrap();
    let provider = FakeProvider(BTreeMap::from([(b"two".to_vec(), new_root.clone())]));
    assert!(reconcile(
        &catalog,
        &rebound,
        &provider,
        &request(),
        &HashSet::from([hash.clone()])
    )
    .unwrap()
    .is_empty());
    let photo = catalog.get(id).unwrap().unwrap();
    assert_eq!(photo.develop, develop);
    assert_eq!(photo.cull.rating, 4);
    assert_eq!(photo.cull.flag, Flag::Pick);
    assert_eq!(photo.cull.label, ColorLabel::Green);
    assert_eq!(photo.path, original);
    let summaries = assets(&catalog).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(
        catalog_session::source_display_name(&rebound, &summaries[0]),
        "renamed.dng"
    );
    let binding = CatalogPhoto::new(&catalog, (&photo).into(), &rebound).unwrap();
    let lease = binding.resolve(provider.clone(), request()).unwrap();
    assert_eq!(lease.path(), renamed);
    assert_eq!(binding.display_name(), "renamed.dng");
    drop(lease);
    assert!(binding.resolve(FakeProvider::default(), request()).is_err());
    write_original(&renamed, 17000);
    assert!(binding.resolve(provider.clone(), request()).is_err());
    write_original(&original, 8000);
    let both = FakeProvider(BTreeMap::from([
        (b"one".to_vec(), original.parent().unwrap().into()),
        (b"two".to_vec(), new_root.clone()),
    ]));
    let lease = binding.resolve(both, request()).unwrap();
    assert_eq!(lease.path(), original);
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, develop);
}

#[test]
fn stale_grant_fails_migration_without_deleting_legacy_binding() {
    let dir = tempfile::tempdir().unwrap();
    let registry_path = dir.path().join("FilesLibrary.json");
    let original = dir.path().join("other/fixture.dng");
    write_original(&original, 2000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let registry = Registry::load(&registry_path)
        .unwrap()
        .prepare(&registry_path, vec![source("old", b"old", &hash)])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = Catalog::open(catalog_path(&registry_path)).unwrap();
    assert_eq!(
        reconcile(
            &catalog,
            &registry,
            &FakeProvider::default(),
            &request(),
            &HashSet::new()
        )
        .unwrap()
        .len(),
        1
    );
    assert!(assets(&catalog).unwrap().is_empty());
    assert_eq!(Registry::load(&registry_path).unwrap().len(), 1);
    let registry = registry
        .prepare(&registry_path, vec![source("other", b"new", &hash)])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let provider = FakeProvider(BTreeMap::from([(
        b"new".to_vec(),
        original.parent().unwrap().into(),
    )]));
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    assert_eq!(assets(&catalog).unwrap().len(), 1);
}

#[test]
fn durable_edit_history_reconstructs_undo_redo_and_preserves_other_controls() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("shared.rpedb");
    let original = dir.path().join("image/fixture.dng");
    write_original(&original, 8000);
    let catalog = Rc::new(Catalog::open(&db_path).unwrap());
    let imported =
        rpe_catalog::import::import_files(&catalog, &[original], rpe_catalog::RollPolicy::First)
            .unwrap();
    let id = imported.imported[0];
    let asset = catalog.get(id).unwrap().unwrap();
    let imported_recipe = asset.develop.clone();
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    history.working_mut().exposure = 0.8;
    history.working_mut().saturation = 5.0;
    assert!(history.commit());
    history.working_mut().contrast = 12.0;
    assert!(history.commit());
    assert!(history.undo());
    let expected = history.working().clone();
    assert_eq!(expected.exposure, 0.8);
    assert_eq!(expected.contrast, 0.0);
    drop(history);
    drop(catalog);
    let catalog = Rc::new(Catalog::open(&db_path).unwrap());
    let asset = catalog.get(id).unwrap().unwrap();
    assert_eq!(asset.develop, expected);
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    assert!(history.can_redo());
    assert!(history.redo());
    assert_eq!(history.working().contrast, 12.0);
    assert!(history.undo());
    assert!(history.undo());
    assert_eq!(history.working(), &imported_recipe);
    assert!(history.redo());
    assert_eq!(history.working(), &expected);
    drop(history);
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, expected);
}

#[test]
fn fresh_local_catalog_uses_released_v2_recipe_and_preserves_mask_on_desktop() {
    use rpe_core::{
        develop::{Mask, MaskGeometry, RasterSource},
        CpuRenderer, ProcessVersion, RenderParams, Renderer, V2Minor,
    };
    let dir = tempfile::tempdir().unwrap();
    let registry_path = dir.path().join("FilesLibrary.json");
    let provider_root = dir.path().join("photos");
    let original = provider_root.join("fixture.dng");
    write_original(&original, 8000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let registry = Registry::load(&registry_path)
        .unwrap()
        .prepare(&registry_path, vec![source("photos", b"one", &hash)])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = Rc::new(catalog_session::open_local(&registry_path).unwrap());
    let provider = FakeProvider(BTreeMap::from([(b"one".to_vec(), provider_root)]));
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    let id = assets(&catalog).unwrap()[0].id;
    let asset = catalog.get(id).unwrap().unwrap();
    assert_eq!(asset.develop.process_version, ProcessVersion::V2);
    assert_eq!(asset.develop.v2_minor, V2Minor::V2_1);
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    let mut mask = Mask::from_geometry(
        MaskGeometry::raster_from_coverage_with_source(
            2,
            2,
            &[0.0, 0.5, 1.0, 1.0],
            Some(RasterSource::Subject),
        )
        .with_frame(0),
    );
    mask.components[0].anchor = Some(asset.develop.crop.unwrap_or_default());
    mask.adjustments.exposure = 0.7;
    history.working_mut().masks.push(mask.clone());
    assert!(history.commit());
    let photo = CatalogPhoto::new(
        &catalog,
        (&catalog.get(id).unwrap().unwrap()).into(),
        &registry,
    )
    .unwrap();
    let lease = photo.resolve(provider, request()).unwrap();
    let raw = rpe_core::raw::decode_editable(lease.path(), 0).unwrap();
    let expected = CpuRenderer::default()
        .render(&raw, history.working(), &RenderParams::full())
        .unwrap()
        .image
        .rgba;
    drop(lease);
    drop(history);
    drop(catalog);
    let desktop = Rc::new(Catalog::open(catalog_path(&registry_path)).unwrap());
    let asset = desktop.get(id).unwrap().unwrap();
    assert_eq!(asset.develop.masks, vec![mask]);
    assert_eq!(asset.develop.v2_minor, V2Minor::V2_1);
    let raw = rpe_core::raw::decode_editable(&asset.path, 0).unwrap();
    assert_eq!(
        CpuRenderer::default()
            .render(&raw, &asset.develop, &RenderParams::full())
            .unwrap()
            .image
            .rgba,
        expected
    );
    let mut history = EditHistory::from_catalog(desktop, &asset).unwrap();
    assert!(history.undo());
    assert!(history.working().masks.is_empty());
    assert!(history.redo());
    assert_eq!(history.working().masks.len(), 1);
}

#[test]
fn existing_v1_local_catalog_keeps_its_import_process() {
    let dir = tempfile::tempdir().unwrap();
    let registry_path = dir.path().join("FilesLibrary.json");
    let catalog = Catalog::open(catalog_path(&registry_path)).unwrap();
    assert_eq!(rpe_catalog::v2_choice::read(&catalog).unwrap(), None);
    drop(catalog);
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    assert_eq!(rpe_catalog::v2_choice::read(&catalog).unwrap(), None);
    let original = dir.path().join("photos/fixture.dng");
    write_original(&original, 8000);
    let result =
        rpe_catalog::import::import_files(&catalog, &[original], rpe_catalog::RollPolicy::First)
            .unwrap();
    assert_eq!(
        catalog
            .get(result.imported[0])
            .unwrap()
            .unwrap()
            .develop
            .process_version,
        rpe_core::ProcessVersion::V1
    );
}

#[test]
fn same_path_different_bytes_cannot_replace_an_existing_photo() {
    let dir = tempfile::tempdir().unwrap();
    let registry_path = dir.path().join("FilesLibrary.json");
    let original = dir.path().join("photos/fixture.dng");
    write_original(&original, 8000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let registry = Registry::load(&registry_path)
        .unwrap()
        .prepare(&registry_path, vec![source("photos", b"one", &hash)])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    let provider = FakeProvider(BTreeMap::from([(
        b"one".to_vec(),
        original.parent().unwrap().into(),
    )]));
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    let summary = assets(&catalog).unwrap()[0].clone();
    catalog.set_rating(summary.id, 5).unwrap();
    let asset = catalog.get(summary.id).unwrap().unwrap();
    let mut edit = asset.develop.clone();
    edit.exposure = 1.5;
    catalog.update_develop(asset.id, &edit).unwrap();
    write_original(&original, 10000);
    let replacement_hash = rpe_catalog::import::hash_file(&original).unwrap();
    let registry = registry
        .prepare(
            &registry_path,
            vec![source("photos", b"one", &replacement_hash)],
        )
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let failures = reconcile(
        &catalog,
        &registry,
        &provider,
        &request(),
        &HashSet::from([replacement_hash]),
    )
    .unwrap();
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("different photo"));
    assert_eq!(assets(&catalog).unwrap().len(), 1);
    let asset = catalog.get(summary.id).unwrap().unwrap();
    assert_eq!(asset.develop, edit);
    assert_eq!(asset.cull.rating, 5);
    assert_eq!(asset.content_hash, hash);
    let binding = CatalogPhoto::new(&catalog, (&asset).into(), &registry).unwrap();
    assert!(binding.resolve(provider, request()).is_err());
}

#[test]
fn launch_reconciliation_preserves_hidden_photos_and_explicit_import_restores() {
    let dir = tempfile::tempdir().unwrap();
    let registry_path = dir.path().join("FilesLibrary.json");
    let original = dir.path().join("photos/fixture.dng");
    write_original(&original, 8000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let registry = Registry::load(&registry_path)
        .unwrap()
        .prepare(&registry_path, vec![source("photos", b"one", &hash)])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    let provider = FakeProvider(BTreeMap::from([(
        b"one".to_vec(),
        original.parent().unwrap().into(),
    )]));
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    let id = assets(&catalog).unwrap()[0].id;
    catalog.hide_assets(&[id]).unwrap();
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    assert!(assets(&catalog).unwrap().is_empty());
    assert!(reconcile(
        &catalog,
        &registry,
        &provider,
        &request(),
        &HashSet::from([hash])
    )
    .unwrap()
    .is_empty());
    assert_eq!(assets(&catalog).unwrap()[0].id, id);
}

fn card_grant() -> Grant {
    Grant {
        name: "Card".into(),
        bookmark: b"card".to_vec(),
        folder: true,
        managed: false,
    }
}

#[test]
fn interrupted_card_batch_resumes_with_verified_local_originals_and_existing_edits() {
    let app = tempfile::tempdir().unwrap();
    let root = app.path().join("old-container");
    std::fs::create_dir(&root).unwrap();
    let registry_path = root.join("FilesLibrary.json");
    let card = tempfile::tempdir().unwrap();
    let first = card.path().join("DSC001.dng");
    let second = card.path().join("DSC002.dng");
    write_original(&first, 9000);
    write_original(&second, 11000);
    let first_hash = rpe_catalog::import::hash_file(&first).unwrap();
    let second_hash = rpe_catalog::import::hash_file(&second).unwrap();
    let provider = FakeProvider(BTreeMap::from([(b"card".to_vec(), card.path().to_owned())]));
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let cancelled = card_import::run(
        &registry_path,
        Registry::default(),
        vec![card_grant()],
        &provider,
        &lifecycle.request().unwrap(),
        |progress| {
            if matches!(
                progress,
                card_import::Progress::Copying { completed: 1, .. }
            ) {
                lifecycle.cancel();
            }
        },
    );
    assert!(cancelled.is_err());
    let first_asset = assets(&catalog).unwrap();
    assert_eq!(first_asset.len(), 1);
    let first_id = first_asset[0].id;
    assert_eq!(first_asset[0].content_hash, first_hash);
    catalog.set_rating(first_id, 4).unwrap();
    let first_photo = catalog.get(first_id).unwrap().unwrap();
    let mut develop = first_photo.develop.clone();
    develop.exposure = 0.65;
    catalog
        .commit_develop(
            first_photo.versions.active_version_id,
            &develop,
            DevelopAction::Auto,
        )
        .unwrap();
    let registry = Registry::load(&registry_path).unwrap();
    let local = registry.photo(0);
    assert!(local.grant.managed);
    assert!(local.grant.bookmark.is_empty());
    assert!(card_import::run(
        &registry_path,
        registry,
        vec![card_grant()],
        &provider,
        &request(),
        |_| {}
    )
    .unwrap()
    .is_empty());
    assert_eq!(assets(&catalog).unwrap().len(), 2);
    assert_eq!(catalog.get(first_id).unwrap().unwrap().cull.rating, 4);
    assert_eq!(
        catalog.get(first_id).unwrap().unwrap().develop.exposure,
        0.65
    );
    // Reopening the in-place card cannot replace a verified managed binding.
    let registry = Registry::load(&registry_path).unwrap();
    let external = PhotoSource {
        grant: Arc::new(card_grant()),
        relative: "DSC001.dng".into(),
        hash: first_hash.clone(),
    };
    registry.prepare(&registry_path, vec![external]).unwrap();
    Registry::commit(&registry_path).unwrap();
    assert_eq!(rpe_catalog::import::hash_file(&first).unwrap(), first_hash);
    assert_eq!(
        rpe_catalog::import::hash_file(&second).unwrap(),
        second_hash
    );
    drop(card);
    drop(catalog);
    // Reinstall/sandbox relocation invalidates the database's old absolute
    // referenced paths, but the local source grants use the current container.
    let new_root = app.path().join("new-container");
    std::fs::rename(root, &new_root).unwrap();
    let registry_path = new_root.join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    let registry = Registry::load(&registry_path).unwrap();
    assert!(registry.candidates(&first_hash)[0] == local);
    for summary in assets(&catalog).unwrap() {
        let hash = summary.content_hash.clone();
        let photo = CatalogPhoto::new(&catalog, summary, &registry).unwrap();
        let original = photo.resolve(FakeProvider::default(), request()).unwrap();
        assert!(original.path().starts_with(&new_root));
        assert_eq!(
            rpe_catalog::import::hash_file(original.path()).unwrap(),
            hash
        );
        assert!(photo.display_name().starts_with("DSC"));
    }
}

#[test]
fn published_original_recovers_without_card_before_registry_or_catalog_commit() {
    let app = tempfile::tempdir().unwrap();
    let registry_path = app.path().join("FilesLibrary.json");
    let card = tempfile::tempdir().unwrap();
    let file = card.path().join("DSC001.dng");
    write_original(&file, 9000);
    let hash = rpe_catalog::import::hash_file(&file).unwrap();
    let relative = card_copy::copy_to_library(app.path(), &file, &hash, || false).unwrap();
    // Crash before registry commit: the verified file is the only durable state.
    drop(card);
    let empty = Registry::load(&registry_path).unwrap();
    let recovered = card_import::recover_published(&registry_path, &empty, &request()).unwrap();
    assert_eq!(recovered.len(), 1);
    assert!(recovered[0] == PhotoSource::managed(relative, hash.clone()));
    empty.prepare(&registry_path, recovered).unwrap();
    Registry::commit(&registry_path).unwrap();
    let registry = Registry::load(&registry_path).unwrap();
    // A second crash after registry commit also needs no source card.
    assert!(
        card_import::recover_published(&registry_path, &registry, &request())
            .unwrap()
            .is_empty()
    );
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    assert!(assets(&catalog).unwrap().is_empty());
    assert!(reconcile(
        &catalog,
        &registry,
        &FakeProvider::default(),
        &request(),
        &HashSet::new()
    )
    .unwrap()
    .is_empty());
    let photos = assets(&catalog).unwrap();
    assert_eq!(photos.len(), 1);
    assert_eq!(photos[0].content_hash, hash);
    assert!(!card_copy::pending_import(app.path(), &hash));
    // Simulate a second interrupted import with a catalogued but hidden frame.
    // Startup recovery completes pending imports without undoing later culling.
    catalog.hide_assets(&[photos[0].id]).unwrap();
    let local = registry.photo(0);
    let managed = card_copy::managed_path(app.path(), &local.relative, &hash).unwrap();
    card_copy::copy_to_library(app.path(), &managed, &hash, || false).unwrap();
    assert!(card_copy::pending_import(app.path(), &hash));
    assert!(reconcile(
        &catalog,
        &registry,
        &FakeProvider::default(),
        &request(),
        &HashSet::new()
    )
    .unwrap()
    .is_empty());
    assert!(assets(&catalog).unwrap().is_empty());
    assert!(!card_copy::pending_import(app.path(), &hash));
}

#[test]
fn pending_roll_recovers_missing_frames_without_restoring_hidden_frame() {
    let Some(mut fixtures) = rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"])
    else {
        return;
    };
    let source = fixtures.remove(0);
    let frame_count = rpe_core::frame_count(&source).unwrap();
    assert!(frame_count > 1);
    let app = tempfile::tempdir().unwrap();
    let registry_path = app.path().join("FilesLibrary.json");
    let hash = rpe_catalog::import::hash_file(&source).unwrap();
    let relative = card_copy::copy_to_library(app.path(), &source, &hash, || false).unwrap();
    let registry = Registry::default()
        .prepare(
            &registry_path,
            vec![PhotoSource::managed(relative.clone(), hash.clone())],
        )
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    let file =
        rpe_catalog::organization::locations::ResolvedFile::new(app.path().join(relative), ());
    let report = rpe_catalog::import::import_referenced_file(
        &catalog,
        &file,
        &hash,
        catalog.begin_import(None).unwrap(),
        rpe_catalog::RollPolicy::First,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.imported.len(), 1);
    let first = report.imported[0];
    catalog.set_rating(first, 4).unwrap();
    catalog.hide_assets(&[first]).unwrap();
    assert!(card_copy::pending_import(app.path(), &hash));
    assert!(reconcile(
        &catalog,
        &registry,
        &FakeProvider::default(),
        &request(),
        &HashSet::new()
    )
    .unwrap()
    .is_empty());
    assert_eq!(assets(&catalog).unwrap().len(), frame_count - 1);
    let hidden = catalog.get(first).unwrap().unwrap();
    assert!(hidden.hidden);
    assert_eq!(hidden.cull.rating, 4);
    assert!(!card_copy::pending_import(app.path(), &hash));
    assert!(reconcile(
        &catalog,
        &registry,
        &FakeProvider::default(),
        &request(),
        &HashSet::new()
    )
    .unwrap()
    .is_empty());
    assert_eq!(assets(&catalog).unwrap().len(), frame_count - 1);
}

#[test]
fn dropped_original_is_copied_and_reopens_without_temporary_provider() {
    let app = tempfile::tempdir().unwrap();
    let registry_path = app.path().join("FilesLibrary.json");
    let catalog = catalog_session::open_local(&registry_path).unwrap();
    let external = tempfile::tempdir().unwrap();
    let original = external.path().join("IMG_0123.dng");
    write_original(&original, 9000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let root = app.path().join(staged_drop::DROP_ROOT);
    let first_item = root.join("first");
    let second_item = root.join("second");
    std::fs::create_dir_all(&first_item).unwrap();
    std::fs::create_dir_all(&second_item).unwrap();
    let first_copy = first_item.join("IMG_0123.dng");
    let second_copy = second_item.join("IMG_0123.dng");
    std::fs::copy(&original, &first_copy).unwrap();
    std::fs::copy(&original, &second_copy).unwrap();
    let mut staged = staged_drop::StagedFiles::new(root);
    assert!(staged.push(first_copy.clone()));
    assert!(staged.push(second_copy.clone()));
    assert!(!staged.is_empty());
    assert!(card_import::run(
        &registry_path,
        Registry::default(),
        staged.grants(),
        &staged,
        &request(),
        |_| {},
    )
    .unwrap()
    .is_empty());
    drop(staged);
    assert!(!first_copy.exists());
    assert!(!second_copy.exists());
    assert_eq!(rpe_catalog::import::hash_file(&original).unwrap(), hash);
    let registry = Registry::load(&registry_path).unwrap();
    assert_eq!(registry.len(), 1);
    let local = registry.photo(0);
    assert!(local.grant.managed);
    assert!(local.grant.bookmark.is_empty());
    assert_eq!(
        rpe_catalog::import::hash_file(&app.path().join(local.relative)).unwrap(),
        hash
    );
    drop(catalog);
    let reopened = catalog_session::open_local(&registry_path).unwrap();
    assert_eq!(assets(&reopened).unwrap().len(), 1);
    assert_eq!(assets(&reopened).unwrap()[0].content_hash, hash);
}

#[test]
fn card_and_drop_copies_reject_disguised_jpegs_and_invalid_raws_before_publication() {
    let sources = tempfile::tempdir().unwrap();
    let jpeg = sources.path().join("preview.ARW");
    let image = image::RgbImage::from_pixel(32, 16, image::Rgb([20, 40, 60]));
    image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&jpeg).unwrap())
        .encode_image(&image)
        .unwrap();
    let invalid = sources.path().join("damaged.ARW");
    std::fs::write(&invalid, b"not a RAW file").unwrap();
    let raw = sources.path().join("valid.dng");
    write_original(&raw, 9000);
    let originals = [&jpeg, &invalid, &raw];
    let hashes = originals.map(|file| rpe_catalog::import::hash_file(file).unwrap());

    for dropped in [false, true] {
        let app = tempfile::tempdir().unwrap();
        let registry_path = app.path().join("FilesLibrary.json");
        let catalog = catalog_session::open_local(&registry_path).unwrap();
        let failures = if dropped {
            let root = app.path().join(staged_drop::DROP_ROOT);
            let mut staged = staged_drop::StagedFiles::new(root.clone());
            for (index, source) in originals.iter().enumerate() {
                let directory = root.join(index.to_string());
                std::fs::create_dir_all(&directory).unwrap();
                let file = directory.join(source.file_name().unwrap());
                std::fs::copy(source, &file).unwrap();
                assert!(staged.push(file));
            }
            let failures = card_import::run(
                &registry_path,
                Registry::default(),
                staged.grants(),
                &staged,
                &request(),
                |_| {},
            )
            .unwrap();
            drop(staged);
            assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
            failures
        } else {
            let provider = FakeProvider(BTreeMap::from([(
                b"card".to_vec(),
                sources.path().to_path_buf(),
            )]));
            card_import::run(
                &registry_path,
                Registry::default(),
                vec![card_grant()],
                &provider,
                &request(),
                |_| {},
            )
            .unwrap()
        };
        assert_eq!(failures.len(), 2, "{failures:?}");
        assert!(failures
            .iter()
            .any(|error| error.contains("preview.ARW") && error.contains("JPEG")));
        assert!(failures.iter().any(|error| error.contains("damaged.ARW")));
        let registry = Registry::load(&registry_path).unwrap();
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.photo(0).hash, hashes[2]);
        assert_eq!(assets(&catalog).unwrap().len(), 1);
        for hash in &hashes[..2] {
            assert!(registry.candidates(hash).is_empty());
            assert!(!card_copy::pending_import(app.path(), hash));
            let directory = app.path().join(card_copy::ORIGINALS).join(hash);
            assert!(!directory.exists() || std::fs::read_dir(directory).unwrap().count() == 0);
        }
        assert!(
            card_import::recover_published(&registry_path, &registry, &request())
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        originals.map(|file| rpe_catalog::import::hash_file(file).unwrap()),
        hashes
    );
}

#[test]
fn startup_does_not_register_a_preexisting_invalid_copy() {
    let app = tempfile::tempdir().unwrap();
    let source_dir = tempfile::tempdir().unwrap();
    let source = source_dir.path().join("old-invalid.ARW");
    std::fs::write(&source, b"invalid old original").unwrap();
    let hash = rpe_catalog::import::hash_file(&source).unwrap();
    let relative = card_copy::copy_bytes_to_library(app.path(), &source, &hash, || false).unwrap();
    let registry_path = app.path().join("FilesLibrary.json");
    let registry = Registry::default();
    assert!(
        card_import::recover_published(&registry_path, &registry, &request())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        std::fs::read(app.path().join(relative)).unwrap(),
        b"invalid old original"
    );
    assert_eq!(Registry::load(&registry_path).unwrap().len(), 0);
}

#[test]
fn removed_managed_photo_is_not_recovered_at_launch_and_can_be_explicitly_reimported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("FilesLibrary.json");
    let original = dir.path().join("fixture.dng");
    write_original(&original, 8000);
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let relative = card_copy::copy_to_library(dir.path(), &original, &hash, || false).unwrap();
    let source = PhotoSource::managed(relative.clone(), hash.clone());
    let registry = Registry::default()
        .prepare(&path, vec![source.clone()])
        .unwrap();
    Registry::commit(&path).unwrap();
    let catalog = catalog_session::open_local(&path).unwrap();
    let provider = FakeProvider::default();
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    let id = assets(&catalog).unwrap()[0].id;
    catalog.set_rating(id, 5).unwrap();
    local_backup::remove(catalog, &path, &[id]).unwrap();
    let catalog = catalog_session::open_local(&path).unwrap();
    let registry = Registry::load(&path).unwrap();
    assert!(card_import::recover_published(&path, &registry, &request())
        .unwrap()
        .is_empty());
    assert!(
        reconcile(&catalog, &registry, &provider, &request(), &HashSet::new())
            .unwrap()
            .is_empty()
    );
    assert!(assets(&catalog).unwrap().is_empty());
    assert_eq!(
        rpe_catalog::import::hash_file(&dir.path().join(&relative)).unwrap(),
        hash
    );
    assert_eq!(rpe_catalog::import::hash_file(&original).unwrap(), hash);

    // Copying the same original again explicitly can adopt the existing private
    // bytes. The new catalog row starts with default cull state.
    let reused = card_copy::copy_to_library(dir.path(), &original, &hash, || false).unwrap();
    assert_eq!(reused, relative);
    let registry = registry.prepare(&path, vec![source]).unwrap();
    Registry::commit(&path).unwrap();
    assert!(reconcile(
        &catalog,
        &registry,
        &provider,
        &request(),
        &HashSet::from([hash])
    )
    .unwrap()
    .is_empty());
    let photos = assets(&catalog).unwrap();
    assert_eq!(photos.len(), 1);
    assert_eq!(photos[0].rating, 0);
}
