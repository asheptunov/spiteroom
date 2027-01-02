use rpe_catalog::organization::locations::{Location, LocationResolver, UnavailableKind};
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

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

struct Lease {
    path: PathBuf,
    live: Arc<AtomicUsize>,
}
impl ReadableLease for Lease {
    fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

struct ProviderFixture {
    root: PathBuf,
    live: Arc<AtomicUsize>,
    acquisitions: AtomicUsize,
    interrupt_at: Option<usize>,
    lifecycle: Lifecycle,
}
impl Provider for ProviderFixture {
    type Lease = Lease;
    fn acquire(&self, grant: &[u8], relative: &Path, _: &Request) -> Result<Lease, AccessError> {
        let mount = std::str::from_utf8(grant).unwrap();
        let path = self.root.join(mount).join(relative);
        self.live.fetch_add(1, Ordering::SeqCst);
        let count = self.acquisitions.fetch_add(1, Ordering::SeqCst) + 1;
        if self.interrupt_at == Some(count) {
            self.lifecycle.cancel();
        }
        Ok(Lease {
            path,
            live: self.live.clone(),
        })
    }
}

fn fixture() -> (tempfile::TempDir, Resolver<ProviderFixture>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    for mount in ["a", "b"] {
        let library = root.join(mount).join(rpe_core::brand::MANAGED_LIBRARY_DIR);
        fs::create_dir_all(library.join("Originals")).unwrap();
        fs::write(library.join(".library-id"), TOKEN).unwrap();
    }
    let resolver = Resolver {
        lifecycle: lifecycle.clone(),
        provider: ProviderFixture {
            root,
            live: Arc::new(AtomicUsize::new(0)),
            acquisitions: AtomicUsize::new(0),
            interrupt_at: None,
            lifecycle,
        },
        grants: BTreeMap::from([(TOKEN.to_owned(), vec![b"a".to_vec(), b"b".to_vec()])]),
    };
    (dir, resolver)
}

fn original_dir(resolver: &Resolver<ProviderFixture>, mount: &str) -> PathBuf {
    resolver
        .provider
        .root
        .join(mount)
        .join(rpe_core::brand::MANAGED_LIBRARY_DIR)
        .join("Originals")
}

fn location(relative: &str) -> Location {
    Location::Managed {
        root: TOKEN.to_owned(),
        relative: relative.into(),
    }
}

#[test]
fn enumeration_is_sorted_deduplicated_and_skips_hidden_imports() {
    let (_dir, resolver) = fixture();
    for mount in ["a", "b"] {
        let originals = original_dir(&resolver, mount);
        fs::write(originals.join("z.dng"), []).unwrap();
        fs::write(originals.join(".partial.dng"), []).unwrap();
        fs::create_dir(originals.join(".spiteroom-import-pending")).unwrap();
        fs::write(originals.join(".spiteroom-import-pending/hidden.dng"), []).unwrap();
    }
    fs::write(original_dir(&resolver, "b").join("a.dng"), []).unwrap();
    assert_eq!(
        resolver.enumerate(&location(""), true).unwrap(),
        [location("a.dng"), location("z.dng")]
    );
    assert_eq!(resolver.provider.live.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[test]
fn original_symlink_cannot_escape_originals_even_inside_grant() {
    let (_dir, resolver) = fixture();
    for mount in ["a", "b"] {
        let originals = original_dir(&resolver, mount);
        let outside = originals.parent().unwrap().join("private.dng");
        fs::write(&outside, []).unwrap();
        std::os::unix::fs::symlink(outside, originals.join("escaped.dng")).unwrap();
    }
    for result in resolver.access(&location("escaped.dng")) {
        assert_eq!(result.unwrap_err().kind, UnavailableKind::Permission);
    }
    assert_eq!(resolver.provider.live.load(Ordering::SeqCst), 0);
}

#[test]
fn missing_original_is_not_a_successful_lease() {
    let (_dir, resolver) = fixture();
    for result in resolver.access(&location("missing.dng")) {
        assert_eq!(result.unwrap_err().kind, UnavailableKind::Missing);
    }
    assert_eq!(resolver.provider.live.load(Ordering::SeqCst), 0);
}

#[test]
fn cancellation_during_later_grant_discards_earlier_success_and_releases_all() {
    let (_dir, mut resolver) = fixture();
    fs::write(original_dir(&resolver, "a").join("photo.dng"), []).unwrap();
    fs::write(original_dir(&resolver, "b").join("photo.dng"), []).unwrap();
    resolver.provider.interrupt_at = Some(4);
    let candidates = resolver.access(&location("photo.dng"));
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].as_ref().unwrap_err().detail, "Cancelled");
    assert_eq!(resolver.provider.live.load(Ordering::SeqCst), 0);
}

#[test]
fn cancellation_during_directory_acquisition_returns_no_partial_enumeration() {
    let (_dir, mut resolver) = fixture();
    fs::write(original_dir(&resolver, "a").join("photo.dng"), []).unwrap();
    resolver.provider.interrupt_at = Some(4);
    let error = resolver.enumerate(&location(""), true).unwrap_err();
    assert_eq!(error.detail, "Cancelled");
    assert_eq!(resolver.provider.live.load(Ordering::SeqCst), 0);
}
