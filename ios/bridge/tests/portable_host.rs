use rpe_catalog::{
    organization::locations::{Access, Location, LocationResolver, Unavailable, UnavailableKind},
    portable_session::{CloseStatus, Coordination},
    Catalog, CatalogError, Flag,
};
use spiteroom_ios_bridge::{
    portable_host::{CatalogFolderProvider, PortableHost, WritableCatalogLease},
    AccessError, Lifecycle, Request,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

struct Offline;
impl LocationResolver for Offline {
    fn access(&self, _: &Location) -> Vec<Access> {
        vec![Err(Unavailable::new(
            UnavailableKind::Offline,
            "Originals drive disconnected",
        ))]
    }
    fn enumerate(&self, _: &Location, _: bool) -> Result<Vec<Location>, Unavailable> {
        Err(Unavailable::new(
            UnavailableKind::Offline,
            "Originals drive disconnected",
        ))
    }
}

#[derive(Clone)]
struct Grant {
    directory: PathBuf,
    valid: Arc<AtomicBool>,
    releases: Arc<AtomicUsize>,
    active_batches: Arc<AtomicUsize>,
    batches: Arc<AtomicUsize>,
}
struct Lease(Grant);
struct Batch(Grant);
impl Drop for Batch {
    fn drop(&mut self) {
        self.0.active_batches.fetch_sub(1, Ordering::SeqCst);
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        assert_eq!(std::thread::current().name(), Some("portable-catalog"));
        assert_eq!(self.0.active_batches.load(Ordering::SeqCst), 0);
        self.0.releases.fetch_add(1, Ordering::SeqCst);
    }
}
impl WritableCatalogLease for Lease {
    fn directory(&self) -> &Path {
        &self.0.directory
    }
    fn valid(&self) -> bool {
        self.0.valid.load(Ordering::SeqCst)
    }
    fn coordinate(&self, _: &[PathBuf], request: &Request) -> Result<Coordination, AccessError> {
        if request.cancelled() || !self.valid() {
            return Err(AccessError::Cancelled);
        }
        self.0.batches.fetch_add(1, Ordering::SeqCst);
        self.0.active_batches.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Batch(self.0.clone())))
    }
}
impl CatalogFolderProvider for Grant {
    type Lease = Lease;
    fn acquire(
        &self,
        bookmark: &[u8],
        _filename: &Path,
        request: &Request,
    ) -> Result<Lease, AccessError> {
        if bookmark != b"grant" {
            return Err(AccessError::Permission);
        }
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        Ok(Lease(self.clone()))
    }
}
fn lifecycle() -> Lifecycle {
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    lifecycle
}
fn fixture(directory: &Path) -> Grant {
    let catalog = Catalog::open(directory.join("Library.rpedb")).unwrap();
    // The original is deliberately absent and lives outside the catalog
    // folder. No photos or user-mounted volumes are read by this test.
    let metadata = rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 32 * 16]);
    let originals = tempfile::tempdir().unwrap();
    let original = originals.path().join("synthetic.dng");
    std::fs::write(&original, metadata).unwrap();
    let imported = catalog.begin_import(None).unwrap();
    let hash = rpe_catalog::import::hash_file(&original).unwrap();
    let report = rpe_catalog::import::import_referenced_file(
        &catalog,
        &rpe_catalog::organization::locations::ResolvedFile::new(original.clone(), ()),
        &hash,
        imported,
        rpe_catalog::RollPolicy::Unpack,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.imported.len(), 1);
    std::fs::remove_file(original).unwrap();
    Grant {
        directory: directory.into(),
        valid: Arc::new(AtomicBool::new(true)),
        releases: Arc::new(AtomicUsize::new(0)),
        active_batches: Arc::new(AtomicUsize::new(0)),
        batches: Arc::new(AtomicUsize::new(0)),
    }
}
fn open(
    grant: &Grant,
    lifecycle: &Lifecycle,
    identity: Option<String>,
) -> rpe_catalog::Result<PortableHost> {
    PortableHost::open(
        grant.clone(),
        b"grant".to_vec(),
        Path::new("Library.rpedb"),
        identity,
        Arc::new(Offline),
        lifecycle.request().unwrap(),
    )
}
fn wait_release(grant: &Grant, expected: usize) {
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while grant.releases.load(Ordering::SeqCst) != expected {
        assert!(
            std::time::Instant::now() < until,
            "catalog grant did not close"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn close_reports_ready_only_after_worker_and_scope_drain() {
    let dir = tempfile::tempdir().unwrap();
    let grant = fixture(dir.path());
    let lifecycle = lifecycle();
    let host = open(&grant, &lifecycle, None).unwrap();
    assert_eq!(grant.batches.load(Ordering::SeqCst), 1);
    assert_eq!(grant.active_batches.load(Ordering::SeqCst), 0);
    let active = grant.active_batches.clone();
    assert_eq!(
        host.with_catalog(move |catalog| {
            assert_eq!(active.load(Ordering::SeqCst), 1);
            catalog.count()
        })
        .unwrap(),
        1
    );
    assert_eq!(grant.active_batches.load(Ordering::SeqCst), 0);
    let active = grant.active_batches.clone();
    host.worker()
        .unwrap()
        .read_declared_resources(&[PathBuf::from("fixture.xmp")], move |_| {
            assert_eq!(active.load(Ordering::SeqCst), 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(grant.active_batches.load(Ordering::SeqCst), 0);
    let asset = host
        .with_catalog(|catalog| Ok(catalog.photo_summaries()?[0].id))
        .unwrap();
    assert!(matches!(
        host.with_catalog(move |catalog| catalog.resolve_original(asset)),
        Err(CatalogError::Location(_))
    ));
    host.with_catalog(move |catalog| catalog.set_rating(asset, 4))
        .unwrap();
    let identity = host.identity().to_owned();
    let worker = host.worker().unwrap();
    let (started, start) = mpsc::channel();
    let (finish, finished) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        worker.run(|catalog| {
            started.send(()).unwrap();
            finished.recv().unwrap();
            catalog.set_flag(asset, Flag::Pick)?;
            catalog.count()
        })
    });
    start.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(host.close().unwrap(), CloseStatus::DrainingWorkers(1));
    assert_eq!(grant.active_batches.load(Ordering::SeqCst), 1);
    assert_eq!(grant.releases.load(Ordering::SeqCst), 0);
    assert!(host.worker().is_err());
    finish.send(()).unwrap();
    assert_eq!(worker.join().unwrap().unwrap(), 1);
    assert_eq!(host.close().unwrap(), CloseStatus::Ready);
    assert_eq!(grant.releases.load(Ordering::SeqCst), 1);
    assert_eq!(host.close().unwrap(), CloseStatus::Ready);
    let rebound = open(&grant, &lifecycle, Some(identity)).unwrap();
    rebound
        .with_catalog(move |catalog| {
            let photo = catalog.get(asset)?.unwrap();
            assert_eq!(photo.cull.rating, 4);
            assert_eq!(photo.cull.flag, Flag::Pick);
            Ok(())
        })
        .unwrap();
    assert_eq!(rebound.close().unwrap(), CloseStatus::Ready);
    assert_eq!(grant.releases.load(Ordering::SeqCst), 2);
}

#[test]
fn revoked_or_backgrounded_catalog_drops_idle_session_and_rebind_requires_identity() {
    let dir = tempfile::tempdir().unwrap();
    let grant = fixture(dir.path());
    let lifecycle = lifecycle();
    let host = open(&grant, &lifecycle, None).unwrap();
    let identity = host.identity().to_owned();
    let worker = host.worker().unwrap();
    grant.valid.store(false, Ordering::SeqCst);
    assert!(worker
        .run::<()>(|_| panic!("revoked job must not start"))
        .is_err());
    assert!(host.with_catalog(|catalog| catalog.count()).is_err());
    wait_release(&grant, 1);
    assert!(host.close().is_err());
    grant.valid.store(true, Ordering::SeqCst);
    let different = tempfile::tempdir().unwrap();
    assert!(open(
        &fixture(different.path()),
        &lifecycle,
        Some(identity.clone())
    )
    .is_err());
    let rebound = open(&grant, &lifecycle, Some(identity.clone())).unwrap();
    lifecycle.set_active(false);
    wait_release(&grant, 2);
    lifecycle.set_active(true);
    assert!(rebound.with_catalog(|catalog| catalog.count()).is_err());
    let final_host = open(&grant, &lifecycle, Some(identity)).unwrap();
    assert_eq!(final_host.close().unwrap(), CloseStatus::Ready);
}

#[test]
fn loss_does_not_release_scope_before_in_flight_worker_and_stale_result_cannot_escape() {
    let dir = tempfile::tempdir().unwrap();
    let grant = fixture(dir.path());
    let lifecycle = lifecycle();
    let host = open(&grant, &lifecycle, None).unwrap();
    let worker = host.worker().unwrap();
    let queued = host.worker().unwrap();
    let (started, start) = mpsc::channel();
    let (finish, finished) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        worker.run(|catalog| {
            started.send(()).unwrap();
            finished.recv().unwrap();
            catalog.count()
        })
    });
    start.recv_timeout(Duration::from_secs(5)).unwrap();
    grant.valid.store(false, Ordering::SeqCst);
    assert!(host.with_catalog(|catalog| catalog.count()).is_err());
    assert_eq!(grant.releases.load(Ordering::SeqCst), 0);
    finish.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    wait_release(&grant, 1);
    assert!(queued
        .run::<()>(|_| panic!("revoked queued permit started"))
        .is_err());
    assert!(host.close().is_err());
}

#[test]
fn bounded_catalog_reopens_without_idle_sqlite_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let grant = fixture(dir.path());
    let lifecycle = lifecycle();
    let host = open(&grant, &lifecycle, None).unwrap();
    let start = std::time::Instant::now();
    for _ in 0..30 {
        assert!(!dir.path().join("Library.rpedb-wal").exists());
        assert!(!dir.path().join("Library.rpedb-shm").exists());
        assert_eq!(host.with_catalog(|catalog| catalog.count()).unwrap(), 1);
    }
    eprintln!("30 bounded catalog operations: {:?}", start.elapsed());
    assert_eq!(host.close().unwrap(), CloseStatus::Ready);
    assert_eq!(grant.releases.load(Ordering::SeqCst), 1);
}

#[test]
fn scoped_resource_access_requires_declared_contained_files() {
    let dir = tempfile::tempdir().unwrap();
    let grant = fixture(dir.path());
    let lifecycle = lifecycle();
    let host = open(&grant, &lifecycle, None).unwrap();
    assert!(host
        .worker()
        .unwrap()
        .read_resources::<()>(|_| panic!("undeclared resource read"))
        .is_err());
    std::fs::write(dir.path().join("fixture.xmp"), b"synthetic").unwrap();
    assert_eq!(
        host.worker()
            .unwrap()
            .read_declared_resources(&[PathBuf::from("fixture.xmp")], |db| Ok(std::fs::read(
                db.with_file_name("fixture.xmp")
            )?))
            .unwrap(),
        b"synthetic"
    );
    assert!(host
        .worker()
        .unwrap()
        .read_declared_resources::<()>(&[PathBuf::from("../outside.xmp")], |_| panic!(
            "escaped resource read"
        ))
        .is_err());
    wait_release(&grant, 1);
}

#[test]
fn idle_ticket_cannot_delay_clean_close_or_native_release() {
    let temp = tempfile::tempdir().unwrap();
    let grant = fixture(temp.path());
    let lifecycle = lifecycle();
    let host = open(&grant, &lifecycle, None).unwrap();
    let ticket = host.worker().unwrap();
    assert_eq!(host.close().unwrap(), CloseStatus::Ready);
    assert_eq!(grant.releases.load(Ordering::SeqCst), 1);
    assert!(ticket
        .run::<()>(|_| panic!("closed ticket started"))
        .is_err());
}
