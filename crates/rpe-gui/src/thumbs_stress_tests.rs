//! Bounds under sustained browsing (#529). Completions are driven by the test:
//! [`finish`] blocks for exactly the decodes in flight, so nothing here depends
//! on how fast a worker runs.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use super::*;
use crate::thumb_pool::{decode_threads, Resolve};

fn key(n: usize) -> ThumbKey {
    ThumbKey::Path(PathBuf::from(format!("{n}.arw")))
}

fn pixel() -> Option<PreviewImage> {
    Some(PreviewImage {
        width: 1,
        height: 1,
        rgba: vec![255; 4],
    })
}

fn store(ctx: &Context, threads: usize, resolve: Resolve) -> ThumbStore {
    ThumbStore {
        pool: Some(Pool::spawn_with(ctx, threads, resolve)),
        ..Default::default()
    }
}

fn instant(ctx: &Context) -> ThumbStore {
    store(ctx, decode_threads(), Arc::new(|_, _| pixel()))
}

/// Complete every decode in flight.
fn finish(store: &mut ThumbStore, ctx: &Context) {
    while !store.in_flight.is_empty() {
        let pool = store.pool.as_ref().expect("pool");
        let (key, image) = pool.recv().expect("a decode worker is still alive");
        store.absorb(ctx, key, image);
    }
}

/// One frame of a surface showing `visible`.
fn frame(store: &mut ThumbStore, ctx: &Context, visible: std::ops::Range<usize>) {
    store.pump(ctx);
    for n in visible {
        store.lookup(key(n), true);
    }
}

fn assert_bounded(store: &ThumbStore) {
    assert!(store.in_flight.len() <= decode_threads());
    assert!(store.pending.len() <= QUEUE_DEPTH);
    assert!(store.textures.len() <= LIVE_CAP);
    assert!(store.recent.len() <= store.textures.len());
    assert!(store.samples.len() <= store.textures.len());
}

#[test]
fn holding_right_for_thousands_of_steps_stays_bounded() {
    let ctx = Context::default();
    let mut store = instant(&ctx);
    for step in 0..5_000 {
        frame(&mut store, &ctx, step..step + 12);
        assert_bounded(&store);
        finish(&mut store, &ctx);
    }
    assert!(store.textures.len() <= TEXTURE_CAP);
    // 256 px RGBA thumbnails: the cap is what bounds texture memory.
    assert_eq!(store.samples.len(), store.textures.len());
}

#[test]
fn a_distant_jump_overtakes_queued_work() {
    let ctx = Context::default();
    let order = Arc::new(Mutex::new(Vec::new()));
    let seen = order.clone();
    let resolve: Resolve = Arc::new(move |path, _| {
        seen.lock().unwrap().push(path.to_path_buf());
        pixel()
    });
    let mut store = store(&ctx, 1, resolve);
    frame(&mut store, &ctx, 0..100);
    frame(&mut store, &ctx, 0..100); // dispatches the first few
    let already_running = store.in_flight.len();
    finish(&mut store, &ctx);
    for _ in 0..20 {
        frame(&mut store, &ctx, 9_000..9_010);
        finish(&mut store, &ctx);
    }
    let order = order.lock().unwrap();
    // The jump frame pumps before the grid has asked for the new viewport, so
    // one more old batch can leave. Nothing old follows it.
    let stale = already_running + decode_threads();
    assert_eq!(order.len(), stale + 10, "the old backlog is gone");
    for path in &order[stale..] {
        assert!(path.to_string_lossy().starts_with("90"), "{path:?}");
    }
}
#[test]
fn a_panicking_decode_releases_its_slot_and_keeps_the_pool() {
    let ctx = Context::default();
    let resolve: Resolve = Arc::new(|path, _| {
        assert!(!path.starts_with("0.arw"), "injected decoder panic");
        assert!(!path.starts_with("1.arw"), "injected decoder panic");
        pixel()
    });
    // One thread: a lost worker would leave nothing to answer.
    let mut store = store(&ctx, 1, resolve);
    for _ in 0..10 {
        frame(&mut store, &ctx, 0..6);
        finish(&mut store, &ctx);
    }
    assert!(!store.is_busy());
    assert_eq!(store.textures.len(), 6);
    assert_eq!(store.textures.values().filter(|t| t.is_none()).count(), 2);
    assert_eq!(store.dispatched(), 6, "a failure is not retried");
}

#[test]
fn more_visible_cells_than_the_cache_cap_still_settles() {
    let ctx = Context::default();
    let mut store = instant(&ctx);
    for _ in 0..400 {
        frame(&mut store, &ctx, 0..500);
        finish(&mut store, &ctx);
    }
    assert_eq!(
        store.dispatched(),
        500,
        "visible cells are not decoded again"
    );
    assert!(!store.is_busy());
}

#[test]
fn an_impossibly_large_viewport_stops_at_the_hard_cap() {
    let ctx = Context::default();
    let mut store = instant(&ctx);
    for _ in 0..600 {
        frame(&mut store, &ctx, 0..LIVE_CAP + 80);
        finish(&mut store, &ctx);
        assert_bounded(&store);
    }
    assert!(store.dispatched() <= LIVE_CAP as u64);
    frame(&mut store, &ctx, 0..LIVE_CAP + 80);
    assert!(
        !store.take_undispatched(),
        "a full grid must not keep painting"
    );
}

#[test]
fn dropping_the_store_releases_its_workers() {
    let ctx = Context::default();
    let (alive, exited) = mpsc::channel::<()>();
    let alive = Mutex::new(alive);
    let resolve: Resolve = Arc::new(move |_, _| {
        let _keep = &alive;
        pixel()
    });
    let mut store = store(&ctx, 3, resolve);
    frame(&mut store, &ctx, 0..50);
    frame(&mut store, &ctx, 0..50);
    drop(store);
    // Disconnects only once every worker has dropped the work it held.
    assert!(exited.recv().is_err());
}
