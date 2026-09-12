//! Unit tests for the persistent thumbnail cache (#345).

use super::*;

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
        matches!(cache.get(&src), Cached::Miss),
        "nothing cached yet"
    );
    cache.put(&src, &sample(64, 32));

    match cache.get(&src) {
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

    cache.put_none(&src);
    assert!(
        matches!(cache.get(&src), Cached::NoPreview),
        "a remembered absence must not read back as a miss, or the expensive \
         render_preview fallback re-runs on every launch"
    );
}

#[test]
fn key_changes_when_the_source_mtime_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let src = source(tmp.path(), "edited.arw");
    cache.put(&src, &sample(64, 32));
    assert!(matches!(cache.get(&src), Cached::Image(_)));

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
        matches!(cache.get(&src), Cached::Miss),
        "an edited original must self-invalidate"
    );
}

#[test]
fn key_changes_when_the_format_version_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let src = source(tmp.path(), "a.arw");
    let mtime = ThumbCache::mtime_ns(&src).unwrap();

    let current = ThumbCache::stem(&src, mtime);
    assert!(
        current.ends_with(&format!("-v{THUMB_CACHE_VERSION}")),
        "the version belongs in the filename: {current}"
    );
    // A bump must produce a different name, so old entries are ignored rather
    // than silently mixed with new ones.
    let bumped = format!(
        "{:x}-{mtime}-v{}",
        {
            let mut h = Sha256::new();
            h.update(src.as_os_str().as_encoded_bytes());
            h.finalize()
        },
        THUMB_CACHE_VERSION + 1
    );
    assert_ne!(current, bumped);
}

#[test]
fn distinct_paths_get_distinct_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path().join("thumbs"));
    let a = source(tmp.path(), "a.arw");
    let b = source(tmp.path(), "b.arw");

    cache.put(&a, &sample(64, 32));
    assert!(matches!(cache.get(&a), Cached::Image(_)));
    assert!(
        matches!(cache.get(&b), Cached::Miss),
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
        cache.get(&tmp.path().join("gone.arw")),
        Cached::Miss
    ));
}

#[test]
fn a_corrupt_entry_reads_back_as_a_miss() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("thumbs");
    let cache = ThumbCache::new(root.clone());
    let src = source(tmp.path(), "a.arw");
    cache.put(&src, &sample(64, 32));

    // Truncate the stored JPEG: a half-written entry must be regenerated, not
    // surfaced as an error or a panic.
    let stem = ThumbCache::stem(&src, ThumbCache::mtime_ns(&src).unwrap());
    std::fs::write(root.join(format!("{stem}.jpg")), b"garbage").unwrap();
    assert!(matches!(cache.get(&src), Cached::Miss));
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
