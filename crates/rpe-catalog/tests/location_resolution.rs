use rpe_catalog::organization::{
    locations::{
        Access, DesktopResolver, Location, LocationResolver, ResolvedFile, Unavailable,
        UnavailableKind,
    },
    Organization,
};
use rpe_catalog::{import::import_managed_dir, Catalog, CatalogError, RollPolicy};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

struct Lease(Arc<AtomicUsize>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

type Copy = std::result::Result<PathBuf, UnavailableKind>;
struct FakeResolver {
    root: String,
    relative: PathBuf,
    copies: Mutex<Vec<Copy>>,
    additional: Mutex<Vec<Location>>,
    leases: Arc<AtomicUsize>,
}
impl LocationResolver for FakeResolver {
    fn access(&self, location: &Location) -> Vec<Access> {
        assert_eq!(
            location,
            &Location::Managed {
                root: self.root.clone(),
                relative: self.relative.clone()
            }
        );
        self.copies
            .lock()
            .unwrap()
            .iter()
            .map(|copy| match copy {
                Ok(path) => {
                    self.leases.fetch_add(1, Ordering::SeqCst);
                    Ok(ResolvedFile::new(path.clone(), Lease(self.leases.clone())))
                }
                Err(kind) => Err(Unavailable::new(*kind, "injected unavailable location")),
            })
            .collect()
    }

    fn enumerate(
        &self,
        directory: &Location,
        recursive: bool,
    ) -> std::result::Result<Vec<Location>, Unavailable> {
        assert!(recursive);
        assert_eq!(
            directory,
            &Location::Managed {
                root: self.root.clone(),
                relative: PathBuf::new()
            }
        );
        let mut entries = vec![Location::Managed {
            root: self.root.clone(),
            relative: self.relative.clone(),
        }];
        entries.extend(self.additional.lock().unwrap().iter().cloned());
        Ok(entries)
    }
}

fn registered_library(path: &Path, root: &Path) -> String {
    let catalog = Catalog::open(path).unwrap();
    Organization {
        managed: true,
        group: false,
        root: root.to_owned(),
    }
    .save(&catalog)
    .unwrap();
    fs::read_to_string(
        root.join(rpe_core::brand::MANAGED_LIBRARY_DIR)
            .join(".library-id"),
    )
    .unwrap()
}

fn raw() -> Vec<u8> {
    let samples = (0..32 * 16).map(|n| 8000 + n * 36).collect::<Vec<u16>>();
    rpe_core::test_support::mosaic_dng(32, 16, &samples)
}

#[test]
fn managed_import_reopens_through_another_mount_without_rewriting_photo() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let db = tmp.join("catalog.rpedb");
    let binding = tmp.join("desktop");
    fs::create_dir(&binding).unwrap();
    let root = registered_library(&db, &binding);
    let a = tmp.join("first-mount.dng");
    let b = tmp.join("second-mount.dng");
    fs::write(&a, raw()).unwrap();
    fs::copy(&a, &b).unwrap();
    let relative = PathBuf::from("shoot/DSC_01.dng");
    let resolver = Arc::new(FakeResolver {
        root: root.clone(),
        relative: relative.clone(),
        copies: Mutex::new(vec![Ok(a.clone()), Ok(b.clone())]),
        additional: Mutex::default(),
        leases: Arc::default(),
    });
    let (catalog, _) = Catalog::open_with_resolver(&db, Some(resolver.clone())).unwrap();
    resolver
        .additional
        .lock()
        .unwrap()
        .push(Location::Referenced("outside.dng".into()));
    assert!(import_managed_dir(&catalog, &root, Path::new(""), true, RollPolicy::Unpack).is_err());
    assert_eq!(catalog.count().unwrap(), 0);
    resolver.additional.lock().unwrap().clear();
    let report =
        import_managed_dir(&catalog, &root, Path::new(""), true, RollPolicy::Unpack).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.imported.len(), 1);
    let id = report.imported[0];
    assert_eq!(resolver.leases.load(Ordering::SeqCst), 0);
    let original = catalog.get(id).unwrap().unwrap();
    assert_eq!(
        original.path,
        binding
            .join(rpe_core::brand::MANAGED_LIBRARY_DIR)
            .join("Originals")
            .join(&relative)
    );
    assert_eq!(original.filename, "DSC_01.dng");
    let uid = rpe_catalog::portable::identity(&catalog, rpe_catalog::portable::Entity::Photo(id))
        .unwrap();
    drop(catalog);
    // The first copy has gone offline; a denied second copy must not cause
    // a delete or a rebind to another path.
    *resolver.copies.lock().unwrap() = vec![
        Err(UnavailableKind::Offline),
        Err(UnavailableKind::Permission),
    ];
    let (catalog, _) = Catalog::open_with_resolver(&db, Some(resolver.clone())).unwrap();
    let failure = catalog.resolve_original(id).unwrap_err();
    assert!(matches!(
        failure,
        CatalogError::Location(Unavailable {
            kind: UnavailableKind::Permission,
            ..
        })
    ));
    let scan = rpe_catalog::rescan(&catalog).unwrap();
    assert_eq!(scan.newly_missing, [id]);
    assert_eq!(scan.unavailable[0].1.kind, UnavailableKind::Permission);
    assert_eq!(catalog.count().unwrap(), 1);
    // A new lease on the other device needs no catalog path rewrite.
    fs::write(&a, b"corrupt copy").unwrap();
    *resolver.copies.lock().unwrap() = vec![Ok(a), Ok(b.clone())];
    let resolved = catalog.resolve_original(id).unwrap();
    assert_eq!(resolved.path(), b);
    assert_eq!(resolver.leases.load(Ordering::SeqCst), 1);
    let decoded =
        rpe_core::raw::decode_editable(resolved.path(), original.frame_index as usize).unwrap();
    assert_eq!(decoded.metadata.width, original.metadata.width);
    drop(resolved);
    assert_eq!(resolver.leases.load(Ordering::SeqCst), 0);
    assert_eq!(rpe_catalog::rescan(&catalog).unwrap().recovered, [id]);
    let reopened = catalog.get(id).unwrap().unwrap();
    assert_eq!(reopened.path, original.path);
    assert_eq!(
        rpe_catalog::portable::identity(&catalog, rpe_catalog::portable::Entity::Photo(id))
            .unwrap(),
        uid
    );
    assert_eq!(
        rpe_catalog::organization::locations::location(&catalog, id).unwrap(),
        Location::Managed { root, relative }
    );
}

#[test]
fn desktop_provider_distinguishes_wrong_drive_and_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let token = registered_library(&root.join("catalog.rpedb"), &root);
    let location = Location::Managed {
        root: token.clone(),
        relative: "a.dng".into(),
    };
    let mut resolver = DesktopResolver::default();
    resolver.bind(&token, root.join("not-mounted"));
    assert_eq!(
        resolver.access(&location).pop().unwrap().unwrap_err().kind,
        UnavailableKind::Offline
    );
    let mut resolver = DesktopResolver::default();
    resolver.bind(token, root.clone());
    assert_eq!(
        resolver.access(&location).pop().unwrap().unwrap_err().kind,
        UnavailableKind::Missing
    );
    let base = root
        .join(rpe_core::brand::MANAGED_LIBRARY_DIR)
        .join("Originals");
    assert_eq!(
        resolver.enumerate(&location, true).unwrap_err().kind,
        UnavailableKind::Missing
    );
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("a.dng"), raw()).unwrap();
    assert_eq!(
        resolver.access(&location).pop().unwrap().unwrap().path(),
        base.join("a.dng")
    );
}

#[test]
fn original_hash_stops_between_chunks_and_matches_normal_import_hash() {
    use rpe_catalog::import::{hash_file, hash_file_until};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("original.raw");
    fs::write(&path, vec![42; 3 * 1024 * 1024]).unwrap();
    assert_eq!(
        hash_file(&path).unwrap(),
        hash_file_until(&path, || false).unwrap()
    );
    let reads = AtomicUsize::new(0);
    let error = hash_file_until(&path, || reads.fetch_add(1, Ordering::Relaxed) == 1).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(reads.load(Ordering::Relaxed), 2);
}

#[test]
fn scoped_reference_import_checks_bytes_and_deduplicates_rebound_file() {
    use rpe_catalog::import::{hash_file, import_referenced_file};
    use std::sync::atomic::AtomicBool;

    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().canonicalize().unwrap().join("fixture.dng");
    fs::write(&original, raw()).unwrap();
    let hash = hash_file(&original).unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let import = catalog.begin_import(None).unwrap();
    let cancel = AtomicBool::new(false);
    let file = ResolvedFile::new(original.clone(), ());
    assert!(import_referenced_file(
        &catalog,
        &file,
        "wrong hash",
        import,
        RollPolicy::Unpack,
        &cancel
    )
    .is_err());
    assert_eq!(catalog.count().unwrap(), 0);
    let report =
        import_referenced_file(&catalog, &file, &hash, import, RollPolicy::Unpack, &cancel)
            .unwrap();
    let id = report.imported[0];
    catalog.set_rating(id, 5).unwrap();
    drop(file);
    let renamed = original.with_file_name("renamed.dng");
    fs::rename(&original, &renamed).unwrap();
    let file = ResolvedFile::new(renamed, ());
    let report =
        import_referenced_file(&catalog, &file, &hash, import, RollPolicy::Unpack, &cancel)
            .unwrap();
    assert!(report.failed.is_empty());
    assert_eq!(report.skipped_duplicates, 1);
    let asset = catalog.get(id).unwrap().unwrap();
    assert_eq!(asset.path, original);
    assert_eq!(asset.cull.rating, 5);
    assert_eq!(catalog.count().unwrap(), 1);
}
