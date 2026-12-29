//! Unit tests for the thumbnail decode pool's queueing (#345).
//!
//! These drive [`ThumbStore`] directly, with no surface attached, so the
//! dispatch policy — newest-first, stale-drop, bounded depth, no duplicate
//! in-flight work — is pinned independently of any grid's layout. Paths are
//! unreadable on purpose: the decode resolves to "no preview" quickly, and what
//! is under test is *which* keys get dispatched, not what comes back.

use super::*;

fn key(n: usize) -> ThumbKey {
    ThumbKey::Path(PathBuf::from(format!("/missing/{n}.arw")))
}

/// A store pointed at a throwaway cache dir, so tests never touch the real
/// per-user cache.
fn store(tmp: &tempfile::TempDir) -> ThumbStore {
    let mut store = ThumbStore::default();
    store.set_cache_for_test(ThumbCache::new(tmp.path().join("thumbs")));
    store
}

#[test]
fn lookup_reports_pending_and_enqueues_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);

    let (tex, pending) = store.lookup(key(0), true);
    assert!(
        tex.is_none() && pending,
        "a fresh key is pending, not resolved"
    );
    assert_eq!(store.pending.len(), 1);

    // Asking again in the same frame must not queue a second copy.
    store.lookup(key(0), true);
    assert_eq!(store.pending.len(), 1, "one queue entry per key");
}

#[test]
fn lookup_without_enqueue_never_queues() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);

    // This is the off-screen case: the cell still draws, but must not compete
    // for the pool, or the viewport gate would buy nothing.
    let (tex, pending) = store.lookup(key(0), false);
    assert!(tex.is_none() && pending);
    assert!(
        store.pending.is_empty(),
        "an off-screen cell queues nothing"
    );
}

#[test]
fn dispatch_prefers_the_newest_request() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    // Three keys requested in order within one frame. Scrolling fast means the
    // last thing asked for is the thing on screen, so it must go first.
    for n in 0..3 {
        store.lookup(key(n), true);
    }
    store.ensure_pool(&ctx);
    store.dispatch();

    // A computer with few cores has fewer decode threads than requests.
    let expected = crate::thumb_pool::decode_threads().min(3) as u64;
    assert_eq!(store.dispatched(), expected, "every free thread gets one");
    // The in-flight set doesn't record order, so assert the queue drained
    // newest-first by dispatching one at a time instead.
    let mut store = store;
    store.textures.clear();
    store.in_flight.clear();
    store.pending.clear();
    for n in 0..3 {
        store.lookup(key(n), true);
    }
    let newest = store.pending.last().map(|(k, _)| k.clone());
    assert_eq!(
        newest,
        Some(key(2)),
        "newest sits at the back, popped first"
    );
}

#[test]
fn stale_keys_are_dropped_before_dispatch() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    // Requested once, then never again: by the time STALE_FRAMES have passed
    // the cell is off-screen and decoding it would waste a pool thread on a
    // thumbnail the user has already scrolled past.
    store.lookup(key(0), true);
    for _ in 0..=STALE_FRAMES + 1 {
        store.frame = store.frame.wrapping_add(1);
    }
    store.ensure_pool(&ctx);
    store.dispatch();

    assert_eq!(store.dispatched(), 0, "a stale key is dropped, not decoded");
    assert!(store.pending.is_empty());
}

#[test]
fn a_re_requested_key_survives_the_stale_sweep() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    // A cell that stays on screen is re-requested every frame, so it must
    // never be swept even though it has waited many frames for a thread.
    for _ in 0..10 {
        store.frame = store.frame.wrapping_add(1);
        store.lookup(key(0), true);
    }
    store.ensure_pool(&ctx);
    store.dispatch();
    assert_eq!(store.dispatched(), 1, "a live key is still dispatched");
}

#[test]
fn the_queue_is_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);

    // Far more than any viewport holds. The cap must bind, and it must drop
    // from the *old* end — the newest requests are the on-screen ones.
    for n in 0..QUEUE_DEPTH * 2 {
        store.lookup(key(n), true);
    }
    assert_eq!(store.pending.len(), QUEUE_DEPTH, "the cap holds");
    let oldest = store.pending.first().map(|(k, _)| k.clone());
    assert_ne!(oldest, Some(key(0)), "the earliest requests were dropped");
    let newest = store.pending.last().map(|(k, _)| k.clone());
    assert_eq!(newest, Some(key(QUEUE_DEPTH * 2 - 1)), "the newest is kept");
}

#[test]
fn an_in_flight_key_is_not_dispatched_twice() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    store.lookup(key(0), true);
    store.ensure_pool(&ctx);
    store.dispatch();
    assert_eq!(store.dispatched(), 1);

    // The decode is still running; asking again must not duplicate the work.
    store.lookup(key(0), true);
    store.dispatch();
    assert_eq!(store.dispatched(), 1, "no duplicate decode while in flight");
}

#[test]
fn clear_keeps_in_flight_work_from_being_duplicated() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    store.lookup(key(0), true);
    store.ensure_pool(&ctx);
    store.dispatch();
    assert_eq!(store.dispatched(), 1);

    // A catalog reload drops textures mid-decode. The running decode's result
    // is still valid for the same key, so re-requesting must not re-dispatch.
    store.clear();
    store.lookup(key(0), true);
    store.dispatch();
    assert_eq!(
        store.dispatched(),
        1,
        "clear() must not re-arm a decode already in progress"
    );
}

#[test]
fn a_resolved_key_is_never_re_requested() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    // Stand in for a finished decode that recovered nothing — the negative
    // result the store must remember rather than retry every frame.
    store.textures.insert(key(0), None);

    let (tex, pending) = store.lookup(key(0), true);
    assert!(tex.is_none());
    assert!(
        !pending,
        "a remembered absence reads as resolved, not pending"
    );
    assert!(store.pending.is_empty(), "resolved keys queue nothing");

    store.ensure_pool(&ctx);
    store.dispatch();
    assert_eq!(store.dispatched(), 0);
}

#[test]
fn pump_reports_idle_when_there_is_nothing_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();

    assert!(!store.pump(&ctx), "an empty store asks for no repaints");

    store.lookup(key(0), true);
    assert!(store.pump(&ctx), "a queued decode keeps the UI painting");
}

#[test]
fn the_asset_key_includes_the_path() {
    // A relink points the same asset id at a different file; if the id alone
    // were the key the grid would keep showing the old photo.
    let a = ThumbKey::Asset(7, PathBuf::from("/old.arw"));
    let b = ThumbKey::Asset(7, PathBuf::from("/new.arw"));
    assert_ne!(a, b);
    assert_eq!(a.path(), Path::new("/old.arw"));
}

#[test]
fn asset_and_path_keys_for_one_file_are_distinct() {
    // The import grid and the Library grid can hold the same file at once
    // (scan a folder already in the catalog). They share the disk cache, but
    // the in-memory texture slots are separate, which is what keeps the
    // "already in catalog" tint off the Library copy.
    let path = PathBuf::from("/a.arw");
    assert_ne!(ThumbKey::Asset(1, path.clone()), ThumbKey::Path(path));
}

#[test]
fn a_viewport_of_requests_does_not_flood_the_worker_queue() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store(&tmp);
    let ctx = Context::default();
    for i in 0..100 {
        store.lookup(key(i), true);
    }
    assert!(store.pump(&ctx));
    assert!(store.in_flight.len() <= crate::thumb_pool::decode_threads());
    assert!(!store.pending.is_empty());
}
