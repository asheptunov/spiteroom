//! Unit tests for the persistent thumbnail cache (#345).

use super::*;

fn get(cache: &ThumbCache, path: &std::path::Path) -> Cached {
    cache.get(cache.stamp(path, 0).as_ref())
}

fn put(cache: &ThumbCache, path: &std::path::Path, img: &PreviewImage) {
    cache.put(&cache.stamp(path, 0).unwrap(), img);
}

/// A tiny solid-colour thumbnail. Dimensions are deliberately not square so a
/// transposed width/height would show up as a mismatch rather than passing.
fn sample(width: u32, height: u32) -> PreviewImage {
    PreviewImage {
        width,
        height,
        rgba: vec![200u8; (width * height * 4) as usize],
    }
}

/// A real file to key against: the cache keys on mtime, so the source has to
/// exist on disk for any of this to be exercised.
fn source(dir: &std::path::Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, b"not really a raw file").unwrap();
    path
}

#[test]
fn round_trips_a_thumbnail_through_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let src = source(tmp.path(), "a.arw");

    assert!(
        matches!(get(&cache, &src), Cached::Miss),
        "nothing cached yet"
    );
    put(&cache, &src, &sample(64, 32));

    match get(&cache, &src) {
        Cached::Image(img) => {
            // JPEG is lossy, so assert on geometry, not bytes.
            assert_eq!((img.width, img.height), (64, 32));
            assert_eq!(img.rgba.len(), 64 * 32 * 4);
        }
        _ => panic!("expected a cached image"),
    }
}

#[test]
fn negative_results_round_trip_as_a_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let src = source(tmp.path(), "no-preview.dng");

    cache.put_none(&cache.stamp(&src, 0).unwrap());
    assert!(
        matches!(get(&cache, &src), Cached::NoPreview),
        "a remembered absence must not read back as a miss, or the expensive \
         render_preview fallback re-runs on every launch"
    );
}

#[test]
fn key_changes_when_the_source_mtime_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let src = source(tmp.path(), "edited.arw");
    put(&cache, &src, &sample(64, 32));
    assert!(matches!(get(&cache, &src), Cached::Image(_)));

    // Rewrite the source with a later mtime: an edit-in-place must invalidate
    // without any explicit eviction step.
    std::fs::write(&src, b"edited in place").unwrap();
    let later = SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&src)
        .unwrap()
        .set_modified(later)
        .unwrap();

    assert!(
        matches!(get(&cache, &src), Cached::Miss),
        "an edited original must self-invalidate"
    );
}

#[test]
fn key_changes_with_the_format_version_the_size_and_the_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let src = source(tmp.path(), "a.arw");
    let original = cache.stamp(&src, 0).unwrap();
    assert!(
        original.0.ends_with(&format!("-v{THUMB_CACHE_VERSION}")),
        "the version belongs in the filename: {}",
        original.0
    );
    assert!(cache.stamp(&src, 1).unwrap().0 != original.0, "roll frames");

    // A replacement that kept the old modification time.
    let modified = std::fs::metadata(&src).unwrap().modified().unwrap();
    std::fs::write(&src, b"a different, longer original file").unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&src)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(cache.stamp(&src, 0).unwrap().0 != original.0);
}

#[test]
fn distinct_paths_get_distinct_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let a = source(tmp.path(), "a.arw");
    let b = source(tmp.path(), "b.arw");

    put(&cache, &a, &sample(64, 32));
    assert!(matches!(get(&cache, &a), Cached::Image(_)));
    assert!(
        matches!(get(&cache, &b), Cached::Miss),
        "one file's thumbnail must never answer for another's"
    );
}

#[test]
fn a_missing_source_is_a_miss_not_a_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    // No mtime to key on, so the cache declines rather than risking a stale
    // hit under a key that can't express the file's version.
    assert!(matches!(
        get(&cache, &tmp.path().join("gone.arw")),
        Cached::Miss
    ));
}

#[test]
fn a_corrupt_entry_reads_back_as_a_miss() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("thumbs");
    let cache = ThumbCache::new(root.clone());
    let src = source(tmp.path(), "a.arw");
    put(&cache, &src, &sample(64, 32));

    // Truncate the stored JPEG: a half-written entry must be regenerated, not
    // surfaced as an error or a panic.
    let entry = cache.entry(&cache.stamp(&src, 0).unwrap(), "jpg");
    std::fs::write(entry, b"garbage").unwrap();
    assert!(matches!(get(&cache, &src), Cached::Miss));
}

#[test]
fn trim_evicts_oldest_first_until_under_the_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("thumbs");
    std::fs::create_dir_all(&root).unwrap();

    // Four 1 KiB entries with increasing mtimes, so LRU order is unambiguous.
    let base = SystemTime::now() - std::time::Duration::from_secs(4_000);
    let mut paths = Vec::new();
    for i in 0..4u32 {
        let path = root.join(format!("e{i}.jpg"));
        std::fs::write(&path, vec![0u8; 1024]).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .set_modified(base + std::time::Duration::from_secs(i as u64 * 100))
            .unwrap();
        paths.push(path);
    }

    // Cap at 2 KiB: the two oldest must go, the two newest must stay.
    let freed = trim(&root, 2 * 1024);
    assert_eq!(freed, 2 * 1024, "freed exactly the two oldest entries");
    assert!(!paths[0].exists() && !paths[1].exists(), "oldest evicted");
    assert!(paths[2].exists() && paths[3].exists(), "newest retained");
}

#[test]
fn trim_under_the_cap_deletes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("thumbs");
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("e.jpg");
    std::fs::write(&entry, vec![0u8; 1024]).unwrap();

    assert_eq!(trim(&root, DEFAULT_CACHE_CAP_BYTES), 0);
    assert!(entry.exists());
}

#[test]
fn trim_ignores_unrelated_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("thumbs");
    std::fs::create_dir_all(&root).unwrap();
    // A partially-written entry from a crashed run, and something that isn't
    // ours at all. Neither counts toward the cap nor gets swept.
    let stray = root.join("e.tmp1234");
    std::fs::write(&stray, vec![0u8; 8192]).unwrap();

    assert_eq!(
        trim(&root, 1024),
        0,
        "non-entries don't count toward the cap"
    );
    assert!(stray.exists());
}

#[test]
fn trim_on_a_missing_directory_is_a_no_op() {
    let tmp = tempfile::tempdir().unwrap();
    // First launch: the cache dir doesn't exist yet.
    assert_eq!(trim(&tmp.path().join("nope"), 1024), 0);
}

/// A thumbnail decoded while its original was being replaced must not be served
/// for the new file after a restart.
#[test]
fn a_file_replaced_mid_decode_is_not_cached_under_its_new_identity() {
    use crate::thumb_pool::resolve;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("thumbs");
    let cache = ThumbCache::new(root.clone());
    let src = source(tmp.path(), "a.arw");

    let stale = resolve(&src, 0, &cache, |path| {
        std::fs::write(path, b"a different, longer original file").unwrap();
        Some(sample(64, 32))
    });
    assert!(stale.is_some());
    let restarted = ThumbCache::new(root.clone());
    assert!(matches!(get(&restarted, &src), Cached::Miss));

    let fresh = resolve(&src, 0, &restarted, |_| Some(sample(32, 16))).unwrap();
    assert_eq!((fresh.width, fresh.height), (32, 16));
    // The next launch answers from disk, without decoding.
    let cached = resolve(&src, 0, &ThumbCache::new(root), |_| panic!("decoded")).unwrap();
    assert_eq!((cached.width, cached.height), (32, 16));
}

/// A reload may follow a replaced file, so a decode asked for before it is
/// dropped and requested again.
#[test]
fn a_decode_that_was_running_at_a_reload_is_discarded() {
    use crate::thumb_pool::{Pool, Response};
    use crate::thumbs::{ThumbKey, ThumbStore};
    let tmp = tempfile::tempdir().unwrap();
    let mut store = ThumbStore::default();
    store.set_cache_for_test(ThumbCache::new(tmp.path().join("thumbs")));
    let (pool, requests, replies) = Pool::manual();
    store.set_pool_for_test(pool);
    let ctx = egui::Context::default();
    let key = ThumbKey::Path(source(tmp.path(), "a.arw"));
    let answer = |store: &mut ThumbStore, width| {
        let request = requests.try_recv().expect("a decode was requested");
        let image = Some(sample(width, 16));
        replies
            .send(Response {
                key: request.key,
                image,
            })
            .unwrap();
        store.pump(&ctx);
    };

    store.lookup(key.clone(), true);
    store.pump(&ctx);
    store.clear();
    answer(&mut store, 64);
    assert!(
        store.lookup(key.clone(), true).0.is_none(),
        "stale pixels shown"
    );
    store.pump(&ctx);
    answer(&mut store, 32);
    assert_eq!(store.lookup(key, true).0.unwrap().size(), [32, 16]);
}
