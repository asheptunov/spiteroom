#[path = "../src/catalog_session.rs"]
mod catalog_session;
#[path = "../src/edit_history.rs"]
mod edit_history;
#[path = "../src/file_registry.rs"]
mod file_registry;

use catalog_session::{assets, catalog_path, reconcile, CatalogPhoto};
use edit_history::EditHistory;
use file_registry::{Grant, PhotoSource, Registry};
use rpe_catalog::{Catalog, DevelopAction, Flag};
use spiteroom_ios_bridge::{resolver::ReadableLease, AccessError, Lifecycle, Provider, Request};
use std::{
    collections::BTreeMap,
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
    assert!(reconcile(&catalog, &registry, &first_provider, &request())
        .unwrap()
        .is_empty());
    let photos = assets(&catalog).unwrap();
    assert_eq!(photos.len(), 1);
    let photo = &photos[0];
    assert_eq!(photo.path, original);
    let id = photo.id;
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
    drop(catalog);
    let new_root = root.join("drive-b");
    std::fs::rename(original.parent().unwrap(), &new_root).unwrap();
    let rebound = registry
        .prepare(&registry_path, vec![source("drive-b", b"two", &hash)])
        .unwrap();
    Registry::commit(&registry_path).unwrap();
    let catalog = Catalog::open(&db_path).unwrap();
    let provider = FakeProvider(BTreeMap::from([(b"two".to_vec(), new_root.clone())]));
    assert!(reconcile(&catalog, &rebound, &provider, &request())
        .unwrap()
        .is_empty());
    let photo = catalog.get(id).unwrap().unwrap();
    assert_eq!(photo.develop, develop);
    assert_eq!(photo.cull.rating, 4);
    assert_eq!(photo.cull.flag, Flag::Pick);
    assert_eq!(assets(&catalog).unwrap().len(), 1);
    let binding = CatalogPhoto::new(&catalog, photo, &rebound).unwrap();
    let lease = binding.resolve(provider.clone(), request()).unwrap();
    assert_eq!(lease.path(), new_root.join("fixture.dng"));
    drop(lease);
    assert!(binding.resolve(FakeProvider::default(), request()).is_err());
    write_original(&new_root.join("fixture.dng"), 17000);
    assert!(binding.resolve(provider, request()).is_err());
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
        reconcile(&catalog, &registry, &FakeProvider::default(), &request())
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
    assert!(reconcile(&catalog, &registry, &provider, &request())
        .unwrap()
        .is_empty());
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
