use rpe_catalog::{
    import::import_managed_dir, organization::Organization, query::QuerySpec, Catalog, RollPolicy,
};
use rpe_core::{CpuRenderer, RenderParams, Renderer};
use spiteroom_ios_bridge::{
    resolver::{ReadableLease, Resolver},
    AccessError, Lifecycle, Provider, Request,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

struct Lease {
    path: PathBuf,
    count: Arc<AtomicUsize>,
}
impl ReadableLease for Lease {
    fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::SeqCst);
    }
}

struct FixtureProvider {
    mount: PathBuf,
    count: Arc<AtomicUsize>,
}
impl Provider for FixtureProvider {
    type Lease = Lease;
    fn acquire(
        &self,
        bookmark: &[u8],
        relative: &Path,
        request: &Request,
    ) -> Result<Lease, AccessError> {
        if bookmark != b"fixture" {
            return Err(AccessError::Permission);
        }
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        let path = self.mount.join(relative);
        if !path.exists() {
            return Err(AccessError::Missing);
        }
        self.count.fetch_add(1, Ordering::SeqCst);
        Ok(Lease {
            path,
            count: self.count.clone(),
        })
    }
}

#[test]
#[cfg(not(feature = "managed-catalog-test"))]
fn managed_catalog_creation_respects_shared_release_guard() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(temp.path().join("catalog.rpedb")).unwrap();
    let error = Organization {
        managed: true,
        group: false,
        root: temp.path().to_owned(),
    }
    .save(&catalog)
    .unwrap_err();
    assert!(matches!(
        error,
        rpe_catalog::CatalogError::SchemaNotReleased(11)
    ));
}

#[test]
#[ignore = "requires --features managed-catalog-test: experimental schema 11"]
fn scoped_import_query_edit_render_and_desktop_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let db = root.join("catalog.rpedb");
    let library = root.join(rpe_core::brand::MANAGED_LIBRARY_DIR);
    let desktop = Catalog::open(&db).unwrap();
    Organization {
        managed: true,
        group: false,
        root: root.clone(),
    }
    .save(&desktop)
    .unwrap();
    drop(desktop);
    let token = fs::read_to_string(library.join(".library-id")).unwrap();
    let originals = library.join("Originals");
    fs::create_dir_all(&originals).unwrap();
    let samples = (0..32 * 16).map(|n| 8000 + n * 36).collect::<Vec<u16>>();
    fs::write(
        originals.join("fixture.dng"),
        rpe_core::test_support::mosaic_dng(32, 16, &samples),
    )
    .unwrap();
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    let count = Arc::new(AtomicUsize::new(0));
    let resolver = Arc::new(Resolver {
        lifecycle,
        provider: FixtureProvider {
            mount: root,
            count: count.clone(),
        },
        grants: BTreeMap::from([(token.clone(), vec![b"fixture".to_vec()])]),
    });
    let (catalog, _) = Catalog::open_with_resolver(&db, Some(resolver)).unwrap();
    let imported =
        import_managed_dir(&catalog, &token, Path::new(""), true, RollPolicy::Unpack).unwrap();
    assert!(imported.failed.is_empty());
    let assets = catalog.query(&QuerySpec::default()).unwrap();
    assert_eq!(assets.len(), 1);
    let asset = &assets[0];
    let id = asset.id;
    let mut edit = asset.develop.clone();
    edit.exposure += 0.75;
    catalog.update_develop(id, &edit).unwrap();
    let rendered = render(&catalog, id, Some(&count));
    assert_eq!(count.load(Ordering::SeqCst), 0);
    drop(catalog);
    let desktop = Catalog::open(&db).unwrap();
    assert_eq!(desktop.get(id).unwrap().unwrap().develop, edit);
    assert_eq!(render(&desktop, id, None), rendered);
}

fn render(catalog: &Catalog, id: rpe_catalog::AssetId, count: Option<&AtomicUsize>) -> Vec<u8> {
    let asset = catalog.get(id).unwrap().unwrap();
    let lease = catalog.resolve_original(id).unwrap();
    if let Some(count) = count {
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
    let raw = rpe_core::raw::decode_editable(lease.path(), asset.frame_index as usize).unwrap();
    let image = CpuRenderer::default()
        .render(&raw, &asset.develop, &RenderParams::full())
        .unwrap()
        .image
        .rgba;
    drop(lease);
    image
}
