#![allow(dead_code)]
#[path = "../src/card_copy.rs"]
mod card_copy;
#[path = "../src/catalog_session.rs"]
mod catalog_session;
#[path = "../src/library_cull.rs"]
mod cull;
#[path = "../src/file_registry.rs"]
mod file_registry;
#[path = "../src/gallery_filters.rs"]
mod gallery_filters;
#[path = "../src/gallery_grid.rs"]
mod gallery_grid;
#[path = "../src/gallery_thumbs.rs"]
mod gallery_thumbs;
#[path = "../src/keyboard.rs"]
mod keyboard;
#[path = "../src/render_denoise.rs"]
mod render_denoise;
#[path = "../src/gallery_selection.rs"]
mod selection;

use eframe::egui;
use gallery_thumbs::Thumbnails;
use spiteroom_ios_bridge::Lifecycle;
use std::{
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

fn lifecycle() -> Lifecycle {
    let lifecycle = Lifecycle::default();
    lifecycle.set_attached(true);
    lifecycle.set_active(true);
    lifecycle
}

#[test]
fn only_the_latest_viewport_is_queued_and_old_results_are_discarded() {
    let (started, starts) = mpsc::channel();
    let (finish, finishes) = mpsc::channel();
    let finishes = Mutex::new(finishes);
    let mut thumbs = Thumbnails::new(Arc::new(move |source: &i64, _, _| {
        started.send(*source).unwrap();
        finishes.lock().unwrap().recv().unwrap();
        None
    }));
    let ctx = egui::Context::default();
    let lifecycle = lifecycle();
    let first = 1;
    let skipped = 2;
    let latest = 3;
    thumbs.update(&ctx, lifecycle.request(), &[first], Some);
    assert_eq!(starts.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
    thumbs.update(&ctx, lifecycle.request(), &[skipped], Some);
    thumbs.update(&ctx, lifecycle.request(), &[latest], Some);
    assert!(starts.try_recv().is_err());
    finish.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        thumbs.update(&ctx, lifecycle.request(), &[latest], Some);
        if let Ok(hash) = starts.try_recv() {
            assert_eq!(hash, 3);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(!thumbs.unavailable(first));
    finish.send(()).unwrap();
    while !thumbs.unavailable(latest) {
        thumbs.update(&ctx, lifecycle.request(), &[latest], Some);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    thumbs.update(&ctx, lifecycle.request(), &[latest], Some);
    assert!(starts.try_recv().is_err());
}

#[test]
fn cache_capacity_and_source_rebind() {
    let ctx = egui::Context::default();
    let lifecycle = lifecycle();
    let mut thumbs = Thumbnails::new(Arc::new(|_, _, _| None));
    for index in 0..65 {
        let photo = index;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !thumbs.unavailable(photo) {
            thumbs.update(&ctx, lifecycle.request(), &[photo], Some);
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
    assert!(!thumbs.unavailable(0));
    assert!(thumbs.unavailable(64));
    thumbs.reset();
    assert!(!thumbs.unavailable(64));
}
