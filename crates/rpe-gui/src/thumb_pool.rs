//! The thumbnail decode pool: worker threads, the messages they exchange with
//! [`ThumbStore`], and the cache-then-decode resolution each one runs.
//!
//! Split out of `thumbs.rs` to keep both files under the architecture budget.
//! The division is by role: `thumbs.rs` owns the UI-side *policy* (which keys to
//! want, in what order, and when to give up on one), this file owns the
//! *mechanism* that answers them. Nothing here touches egui state beyond asking
//! the context to repaint when a decode lands.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use egui::Context;
use rpe_core::PreviewImage;

use crate::textures::{downscale, THUMB_MAX_WIDTH};
use crate::thumb_cache::{Cached, ThumbCache};
use crate::thumbs::ThumbKey;

/// Upper bound on decode threads. Thumbnail decode is latency-sensitive but
/// must not crowd out import probing or the develop render worker.
pub(crate) const MAX_DECODE_THREADS: usize = 4;

/// Tallest thumbnail kept. Width alone does not bound a very tall source.
const THUMB_MAX_HEIGHT: u64 = 1024;

/// What a worker runs for each request.
pub(crate) type Resolve = Arc<dyn Fn(&Path, u32) -> Option<PreviewImage> + Send + Sync>;

/// A decode handed to a worker.
pub(crate) struct Request {
    pub(crate) key: ThumbKey,
}

/// A finished decode coming back. `None` means the file has no recoverable
/// preview — a negative result the store caches so it is not retried.
pub(crate) struct Response {
    pub(crate) key: ThumbKey,
    pub(crate) image: Option<PreviewImage>,
}

/// The decode pool's UI-side handles. Requests go in on one shared channel that
/// every worker receives from, so whichever thread is free takes the next one.
pub(crate) struct Pool {
    tx: Sender<Request>,
    rx: Receiver<Response>,
}

impl Pool {
    /// Spawn the decode threads and return the handles to talk to them.
    pub(crate) fn spawn(ctx: &Context, cache: ThumbCache) -> Self {
        let resolve = Arc::new(move |path: &Path, frame| {
            resolve(path, frame, &cache, |path| {
                crate::textures::decode_thumb(path, frame)
            })
        });
        Self::spawn_with(ctx, decode_threads(), resolve)
    }

    /// [`Self::spawn`] with the work injected, so tests control completions.
    pub(crate) fn spawn_with(ctx: &Context, threads: usize, resolve: Resolve) -> Self {
        let (req_tx, req_rx) = std::sync::mpsc::channel::<Request>();
        let (resp_tx, resp_rx) = std::sync::mpsc::channel::<Response>();
        // One receiver shared by every worker: the first thread free takes the
        // next request, which is the load balancing we want without a
        // per-worker queue to keep even.
        let req_rx = Arc::new(Mutex::new(req_rx));
        for _ in 0..threads {
            let req_rx = req_rx.clone();
            let resp_tx = resp_tx.clone();
            let ctx = ctx.clone();
            let resolve = resolve.clone();
            std::thread::spawn(move || worker_loop(&req_rx, &resp_tx, &ctx, &resolve));
        }
        Self {
            tx: req_tx,
            rx: resp_rx,
        }
    }

    /// A pool with no workers: the test answers requests, in any order.
    #[cfg(test)]
    pub(crate) fn manual() -> (Self, Receiver<Request>, Sender<Response>) {
        let (tx, requests) = std::sync::mpsc::channel();
        let (replies, rx) = std::sync::mpsc::channel();
        (Self { tx, rx }, requests, replies)
    }

    /// Hand `key` to whichever worker is free. `false` means the pool is gone.
    pub(crate) fn send(&self, key: ThumbKey) -> bool {
        self.tx.send(Request { key }).is_ok()
    }

    /// The next finished decode, if one is waiting.
    pub(crate) fn try_recv(&self) -> Option<(ThumbKey, Option<PreviewImage>)> {
        self.rx.try_recv().ok().map(|r| (r.key, r.image))
    }

    /// Block for the next decode. `None` once every worker has exited.
    #[cfg(test)]
    pub(crate) fn recv(&self) -> Option<(ThumbKey, Option<PreviewImage>)> {
        self.rx.recv().ok().map(|r| (r.key, r.image))
    }
}

/// Size of the decode pool: a quarter of the machine's parallelism, at least 2
/// and at most [`MAX_DECODE_THREADS`].
pub(crate) fn decode_threads() -> usize {
    let parallelism = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    (parallelism / 4).clamp(2, MAX_DECODE_THREADS)
}

/// One decode worker: take a request, answer it, repeat until the UI drops the
/// channel. Several of these run against one shared receiver.
fn worker_loop(
    rx: &Arc<Mutex<Receiver<Request>>>,
    tx: &Sender<Response>,
    ctx: &Context,
    resolve: &Resolve,
) {
    loop {
        // Scope the lock to the receive: holding it across the decode would
        // serialize the pool down to one effective thread.
        let req = {
            let Ok(guard) = rx.lock() else {
                break; // a panicking worker poisoned the queue
            };
            match guard.recv() {
                Ok(req) => req,
                Err(_) => break, // UI gone
            }
        };
        // A panic must still answer, or the key keeps its in-flight slot and
        // the pool loses a thread.
        let (path, frame) = (req.key.path(), req.key.frame());
        let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| resolve(path, frame)))
            .unwrap_or_else(|_| {
                crate::logging::log(
                    crate::logging::Level::Error,
                    format!("thumbnail decode panicked: {}", path.display()),
                );
                None
            });
        if tx
            .send(Response {
                key: req.key,
                image,
            })
            .is_err()
        {
            break;
        }
        // Sends don't wake egui on their own.
        //
        // Suppressed under `cfg(test)`: a repaint arriving from a worker thread
        // lands at an arbitrary point in a test's frame loop, and
        // `egui_kittest`'s `Harness::run` *panics* once repaints push it past
        // max_steps (4). That made any test drawing thumbnails intermittently
        // fail on timing rather than behavior. Tests drive frames explicitly
        // instead (`settle_thumbs`), so nothing there needs waking; production
        // keeps the nudge, which is what makes thumbnails appear without the
        // user moving the mouse.
        #[cfg(not(test))]
        ctx.request_repaint();
        #[cfg(test)]
        let _ = ctx;
    }
}

/// Produce `path`'s thumbnail: from the disk cache when it holds a current
/// entry, otherwise by decoding and caching the result. Runs on a worker.
pub(crate) fn resolve(
    path: &Path,
    frame: u32,
    cache: &ThumbCache,
    decode: impl FnOnce(&Path) -> Option<PreviewImage>,
) -> Option<PreviewImage> {
    // Identify the file *before* reading it. If it is replaced mid-decode, the
    // old pixels must not be stored as the new file's thumbnail.
    let stamp = cache.stamp(path, frame);
    match cache.get(stamp.as_ref()) {
        Cached::Image(img) => return Some(img),
        // A remembered "nothing recoverable": don't re-run the expensive
        // render_preview fallback just to fail again.
        Cached::NoPreview => return None,
        Cached::Miss => {}
    }
    let thumb = decode(path).map(|img| downscale(&img, thumb_width(img.width, img.height)));
    if let Some(stamp) = stamp.filter(|s| cache.stamp(path, frame).as_ref() == Some(s)) {
        match &thumb {
            Some(thumb) => cache.put(&stamp, thumb),
            None => cache.put_none(&stamp),
        }
    }
    thumb
}

/// Width to store a thumbnail at: at most [`THUMB_MAX_WIDTH`], narrower when
/// that is what keeps the height within [`THUMB_MAX_HEIGHT`].
fn thumb_width(width: u32, height: u32) -> u32 {
    let by_height = u64::from(width) * THUMB_MAX_HEIGHT / u64::from(height.max(1));
    u64::from(THUMB_MAX_WIDTH).min(by_height).max(1) as u32
}

/// Trim the thumbnail cache to its size cap on a background thread.
///
/// Called once at startup and never mid-session (#345 decision 8): a
/// mid-session sweep could delete an entry the grid is about to ask for.
pub fn spawn_startup_trim() {
    std::thread::spawn(|| {
        let cache = ThumbCache::in_data_dir();
        let freed =
            crate::thumb_cache::trim(cache.root(), crate::thumb_cache::DEFAULT_CACHE_CAP_BYTES);
        if freed > 0 {
            crate::logging::log_line(format!("thumbnail cache: trimmed {freed} bytes"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tall_source_cannot_make_an_oversized_thumbnail() {
        assert_eq!(thumb_width(6000, 4000), THUMB_MAX_WIDTH);
        assert_eq!(thumb_width(4000, 6000), THUMB_MAX_WIDTH);
        let width = thumb_width(1000, 40_000);
        assert!(40_000 * u64::from(width) / 1000 <= THUMB_MAX_HEIGHT);
    }

    #[test]
    fn decode_threads_stay_within_the_intended_band() {
        // The pool must never be 1 (no concurrency) nor large enough to crowd out
        // import probing and the develop render worker.
        let n = decode_threads();
        assert!(
            (2..=MAX_DECODE_THREADS).contains(&n),
            "pool size {n} outside 2..={MAX_DECODE_THREADS}"
        );
    }
}
