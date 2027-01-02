#![allow(dead_code)]

#[path = "../src/card_copy.rs"]
mod card_copy;
#[path = "../src/catalog_session.rs"]
mod catalog_session;
#[path = "../src/copy_originals.rs"]
mod copy_originals;
#[path = "../src/file_registry.rs"]
mod file_registry;

use copy_originals::selection;
use file_registry::{Grant, PhotoSource, Registry};
use rpe_catalog::{Catalog, PhotoSummary, RollPolicy};
use spiteroom_ios_bridge::{resolver::ReadableLease, AccessError, Lifecycle, Provider, Request};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, UNIX_EPOCH},
};

#[derive(Clone)]
struct FakeProvider {
    root: PathBuf,
    active: Arc<AtomicUsize>,
}
struct Lease {
    path: PathBuf,
    active: Arc<AtomicUsize>,
}
impl ReadableLease for Lease {
    fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
}
impl Provider for FakeProvider {
    type Lease = Lease;
    fn acquire(&self, _: &[u8], relative: &Path, request: &Request) -> Result<Lease, AccessError> {
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        let path = self.root.join(relative);
        if !path.is_file() {
            return Err(AccessError::Missing);
        }
        self.active.fetch_add(1, Ordering::Relaxed);
        Ok(Lease {
            path,
            active: self.active.clone(),
        })
    }
}

struct Fixture {
    root: tempfile::TempDir,
    catalog: Catalog,
    registry: Registry,
    registry_path: PathBuf,
    originals: Vec<PathBuf>,
    photos: Vec<PhotoSummary>,
    provider: FakeProvider,
    lifecycle: Lifecycle,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let registry_path = root.path().join("FilesLibrary.json");
        let catalog = Catalog::open(root.path().join("Library.rpedb")).unwrap();
        let grant = Arc::new(Grant {
            name: "test drive".into(),
            bookmark: vec![1],
            folder: true,
            managed: false,
        });
        let mut originals = Vec::new();
        let mut sources = Vec::new();
        for index in 0..3 {
            let relative = PathBuf::from(format!("drive-{index}/IMG.dng"));
            let path = root.path().join(&relative);
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                rpe_core::test_support::mosaic_dng(32, 16, &vec![8000 + index; 512]),
            )
            .unwrap();
            let hash = rpe_catalog::import::hash_file(&path).unwrap();
            originals.push(path);
            sources.push(PhotoSource {
                grant: grant.clone(),
                relative,
                hash,
            });
        }
        let registry = Registry::default()
            .prepare(&registry_path, sources)
            .unwrap();
        Registry::commit(&registry_path).unwrap();
        rpe_catalog::import::import_files(&catalog, &originals, RollPolicy::First).unwrap();
        let mut photos = catalog.photo_summaries().unwrap();
        photos.sort_by_key(|photo| {
            originals
                .iter()
                .position(|path| {
                    rpe_catalog::import::hash_file(path).unwrap() == photo.content_hash
                })
                .unwrap()
        });
        assert_eq!(photos.len(), 3);
        let provider = FakeProvider {
            root: root.path().to_owned(),
            active: Arc::new(AtomicUsize::new(0)),
        };
        let lifecycle = Lifecycle::default();
        lifecycle.set_attached(true);
        lifecycle.set_active(true);
        Self {
            root,
            catalog,
            registry,
            registry_path,
            originals,
            photos,
            provider,
            lifecycle,
        }
    }
    fn items(&self) -> copy_originals::Items {
        selection(self.photos.iter(), &self.catalog, &self.registry)
    }
    fn request(&self) -> Request {
        self.lifecycle.request().unwrap()
    }
    fn destination(&self, path: &Path) -> Result<PathBuf, String> {
        assert_eq!(
            self.provider.active.load(Ordering::Relaxed),
            0,
            "source read lease must end before folder write coordination"
        );
        if !path.is_dir() {
            return Err("Reconnect destination in Files.".into());
        }
        Ok(path.to_owned())
    }
}

#[test]
fn same_folder_roll_dedup_suffix_hash_timestamp_and_catalog_invariance() {
    let f = Fixture::new();
    let root = f.originals[0].parent().unwrap();
    let date = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    fs::File::options()
        .write(true)
        .open(&f.originals[0])
        .unwrap()
        .set_modified(date)
        .unwrap();
    let originals = f
        .originals
        .iter()
        .map(fs::read)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let registry_bytes = fs::read(&f.registry_path).unwrap();
    let mut frame = f.photos[0].clone();
    frame.frame_index += 1;
    let items = selection(
        f.photos.iter().chain(std::iter::once(&frame)),
        &f.catalog,
        &f.registry,
    );
    assert_eq!(
        items.len(),
        3,
        "additional selected frame shares one original"
    );
    let report = copy_originals::run(
        items,
        f.provider.clone(),
        &f.request(),
        || f.destination(root),
        PathBuf::as_path,
        |_| {},
    );
    assert!(report.failed.is_empty());
    assert_eq!(report.cancelled, 0);
    assert_eq!(
        report.copied,
        [
            root.join("IMG-1.dng"),
            root.join("IMG-2.dng"),
            root.join("IMG-3.dng")
        ]
    );
    for (index, copied) in report.copied.iter().enumerate() {
        assert_eq!(fs::read(copied).unwrap(), originals[index]);
        assert_eq!(fs::read(&f.originals[index]).unwrap(), originals[index]);
        assert_eq!(
            fs::metadata(copied).unwrap().modified().unwrap(),
            fs::metadata(&f.originals[index])
                .unwrap()
                .modified()
                .unwrap()
        );
    }
    assert_eq!(fs::read(&f.registry_path).unwrap(), registry_bytes);
    let assets = f.catalog.photo_summaries().unwrap();
    assert_eq!(assets.len(), f.photos.len());
    for photo in &f.photos {
        let current = f.catalog.get(photo.id).unwrap().unwrap();
        assert_eq!(
            current.path,
            f.originals
                .iter()
                .find(|path| rpe_catalog::import::hash_file(path).unwrap() == photo.content_hash)
                .unwrap()
                .clone()
        );
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
}

#[test]
fn damaged_source_and_disappearing_destination_report_partial_copy() {
    let f = Fixture::new();
    let destination = f.root.path().join("destination");
    fs::create_dir(&destination).unwrap();
    fs::write(&f.originals[1], b"changed original").unwrap();
    let report = copy_originals::run(
        f.items(),
        f.provider.clone(),
        &f.request(),
        || f.destination(&destination),
        PathBuf::as_path,
        |finished| {
            if finished == 2 {
                fs::rename(&destination, f.root.path().join("disconnected")).unwrap();
            }
        },
    );
    assert_eq!(report.copied.len(), 1);
    assert_eq!(report.failed.len(), 2);
    assert!(report.failed[0].contains("has changed"));
    assert_eq!(report.failed[0].matches("IMG.dng").count(), 1);
    assert!(report.failed[1].contains("Could not copy IMG.dng."));
    assert_eq!(report.cancelled, 0);
    assert_eq!(
        fs::read_dir(f.root.path().join("disconnected"))
            .unwrap()
            .count(),
        1
    );
    assert!(!destination.exists());
    assert_eq!(fs::read(&f.originals[1]).unwrap(), b"changed original");
}

#[test]
fn cancelling_during_next_destination_acquisition_preserves_only_completed_copy() {
    for local in [true, false] {
        let f = Fixture::new();
        let destination = f.root.path().join("destination");
        fs::create_dir(&destination).unwrap();
        let calls = AtomicUsize::new(0);
        let cancel = Arc::new(AtomicBool::new(false));
        let unrelated = f.request();
        let request = f.request().with_cancellation_flag(cancel.clone());
        let report = copy_originals::run(
            f.items(),
            f.provider.clone(),
            &request,
            || {
                if calls.fetch_add(1, Ordering::Relaxed) == 1 {
                    if local {
                        cancel.store(true, Ordering::Relaxed);
                    } else {
                        f.lifecycle.cancel();
                    }
                }
                f.destination(&destination)
            },
            PathBuf::as_path,
            |_| {},
        );
        assert_eq!(report.copied.len(), 1);
        assert!(report.failed.is_empty());
        assert_eq!(report.cancelled, 2);
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 1);
        assert_eq!(unrelated.cancelled(), !local);
    }
}

#[test]
fn refused_destination_scope_never_writes_a_file() {
    let f = Fixture::new();
    let destination = f.root.path().join("destination");
    fs::create_dir(&destination).unwrap();
    let registry = fs::read(&f.registry_path).unwrap();
    let report = copy_originals::run(
        f.items(),
        f.provider.clone(),
        &f.request(),
        || {
            assert_eq!(f.provider.active.load(Ordering::Relaxed), 0);
            Err("Choose a writable folder in Files.".into())
        },
        PathBuf::as_path,
        |_| {},
    );
    assert_eq!(report.failed.len(), 3);
    assert!(report
        .failed
        .iter()
        .all(|reason| reason.contains("writable folder")));
    assert!(report.copied.is_empty());
    assert_eq!(report.cancelled, 0);
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
    assert_eq!(fs::read(&f.registry_path).unwrap(), registry);
}
