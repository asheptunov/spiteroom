//! Off-UI-thread thumbnail decode with a persistent disk cache (#345).
//!
//! Thumbnails used to decode *synchronously inside the paint loop*: a 256px
//! grid cell cost a full embedded-JPEG decode (~7-10 ms for a 56 MB ARW), or a
//! ~25-50 ms decode+render when the file had no embedded preview. The per-frame
//! budgets that guarded this bounded *how many* stalls happened per frame, not
//! how long a frame took — four decodes is still ~30 ms of blocked UI, a hard
//! 33 fps ceiling for as long as any thumbnail remained uncached.
//!
//! This module follows [`crate::develop_preview`]'s anatomy — worker threads,
//! `mpsc` request/response, a generation counter, texture upload on the UI
//! thread via [`crate::textures::rgba_to_texture`] — with three differences
//! that fall out of thumbnails being *many small* rather than *one large*:
//!
//!   * **A small pool, not one thread.** Decodes are independent, so several
//!     run at once. The pool is deliberately small (`max(2, parallelism/4)`,
//!     capped at 4) so it doesn't contend with import probing, which already
//!     saturates rayon, or with the develop render worker.
//!   * **Newest-first, viewport-scoped dispatch.** Each frame a surface
//!     requests only the keys it wants to draw *now*. The queue is a bounded
//!     LIFO and a key not re-requested within [`STALE_FRAMES`] frames is
//!     dropped before dispatch. That is what makes fast scrolling correct: you
//!     get the thumbnails under the cursor, not the ones you scrolled past.
//!   * **Upload is budgeted, decode is not.** Decode no longer touches the UI
//!     thread at all, so it needs no budget; `ctx.load_texture` does, hence
//!     [`UPLOAD_BUDGET`] finished decodes absorbed per frame.
//!
//! One store, one pool, one cache serve all three thumbnail surfaces (Library
//! grid, import grid, Develop filmstrip), keyed by [`ThumbKey`]. Keeping them
//! on shared machinery is the point: separate paths are exactly what let the
//! import grid and the filmstrip drift into missing the viewport gate and the
//! budget that the Library grid had.

use egui::{Context, TextureHandle};
use rpe_catalog::{Asset, AssetId};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rpe_core::PreviewImage;

use crate::textures::rgba_to_texture;
use crate::thumb_cache::ThumbCache;
use crate::thumb_pool::Pool;

/// How many finished decodes are uploaded as textures per frame. A 256px RGBA
/// upload is cheap but not free, and a just-opened big folder can finish many
/// at once; the rest wait a frame.
const UPLOAD_BUDGET: usize = 16;

/// Bounded depth of the pending LIFO. Comfortably more than any one viewport
/// holds, so the cap only bites when a surface asks for far more than it can
/// draw — in which case the oldest requests are the ones worth dropping.
const QUEUE_DEPTH: usize = 256;

/// A pending key not re-requested for this many frames is dropped before
/// dispatch. Two frames is enough to survive a frame where a cell is briefly
/// not laid out, without holding onto keys from a viewport already scrolled
/// past.
const STALE_FRAMES: u64 = 2;

/// Uploaded textures kept once they leave the screen.
const TEXTURE_CAP: usize = 384;

/// Hard limit, reached only when more than [`TEXTURE_CAP`] cells are on screen
/// at once (small thumbnails on a large display). Evicting a visible texture
/// would decode it again next frame, for as long as the grid stayed open.
const LIVE_CAP: usize = 1024;

/// What a thumbnail is wanted for. Both the catalogued surfaces (keyed by
/// asset id) and the import dialog (keyed by path, since there is no id before
/// import) go through one queue and one cache.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum ThumbKey {
    /// A catalogued asset. The path is part of the key so a relinked or
    /// replaced file never shows the previous file's thumbnail.
    Asset(AssetId, PathBuf),
    /// A later frame of a roll file. The first frame is [`Self::Asset`].
    Frame(AssetId, PathBuf, u32),
    /// A file not (yet) in the catalog — the import dialog's grid.
    Path(PathBuf),
}

impl ThumbKey {
    pub(crate) fn asset(asset: &Asset) -> Self {
        match asset.frame_index {
            0 => Self::Asset(asset.id, asset.path.clone()),
            frame => Self::Frame(asset.id, asset.path.clone(), frame),
        }
    }

    /// The file to decode. Every variant carries one.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Asset(_, path) | Self::Frame(_, path, _) | Self::Path(path) => path,
        }
    }

    /// The frame of [`Self::path`] to decode.
    pub(crate) fn frame(&self) -> u32 {
        match self {
            Self::Frame(_, _, frame) => *frame,
            Self::Asset(..) | Self::Path(_) => 0,
        }
    }
}

/// Thumbnail textures, the decode pool feeding them, and the disk cache under
/// it. Created lazily: the worker threads start on first use, so a headless
/// [`Default`] instance (as in tests) spawns nothing until a surface asks for a
/// thumbnail.
#[derive(Default)]
pub struct ThumbStore {
    /// Uploaded textures. `None` records a decode that recovered nothing, so a
    /// file with no preview isn't re-requested every frame.
    textures: HashMap<ThumbKey, Option<TextureHandle>>,
    pub(crate) samples: HashMap<egui::TextureId, crate::v2_glass::Tile>,
    recent: HashMap<ThumbKey, u64>,
    pool: Option<Pool>,
    /// Keys handed to a worker and not yet answered.
    in_flight: HashSet<ThumbKey>,
    /// In-flight keys asked for before a [`Self::clear`]. The reload may have
    /// replaced the file, so their answers are dropped and asked for again.
    outdated: HashSet<ThumbKey>,
    /// Keys wanted but not yet dispatched, newest last, with the frame each was
    /// last requested on. Drained newest-first.
    pending: Vec<(ThumbKey, u64)>,
    /// A key was queued since the last [`Self::take_undispatched`].
    queued: bool,
    /// Monotonic frame counter driving [`STALE_FRAMES`].
    frame: u64,
    /// Disk cache, overridable in tests. `None` until first use, then either
    /// the data-dir cache or whatever a test injected.
    cache: Option<ThumbCache>,
    /// Count of decodes actually dispatched to a worker, for tests that assert
    /// on request counts rather than on wall time.
    dispatched: u64,
}

impl ThumbStore {
    /// `key`'s texture and whether it is still pending, enqueueing a decode on
    /// a miss when `enqueue` is set.
    ///
    /// **Never blocks and never decodes on the calling thread.** A key with no
    /// texture yet returns `(None, true)` and the caller draws its `…`
    /// placeholder; the texture appears in a later frame. `(None, false)` means
    /// decode already ran and recovered nothing — the caller's `(no preview)`
    /// case.
    ///
    /// Pass `enqueue = false` for a cell outside the viewport: it still shows an
    /// already-decoded texture (scroll-back must not flash placeholders) but
    /// does not compete for the pool. That is the whole prioritization
    /// mechanism, so surfaces must pass their real visibility here.
    pub(crate) fn lookup(&mut self, key: ThumbKey, enqueue: bool) -> (Option<TextureHandle>, bool) {
        if let Some(slot) = self.textures.get(&key) {
            if enqueue {
                self.recent.insert(key, self.frame);
            }
            return (slot.clone(), false);
        }
        if enqueue {
            self.request(key);
        }
        (None, true)
    }

    /// Stand in for a decode that already finished.
    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, key: ThumbKey, texture: Option<TextureHandle>) {
        self.textures.insert(key, texture);
    }

    /// Note that `key` is wanted, so a stale-drop doesn't discard it and the
    /// LIFO sees it as freshly requested.
    fn request(&mut self, key: ThumbKey) {
        if self.in_flight.contains(&key) {
            return;
        }
        if let Some(slot) = self.pending.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = self.frame;
            return;
        }
        self.pending.push((key, self.frame));
        self.queued = true;
        if self.pending.len() > QUEUE_DEPTH {
            // Over depth: the oldest request is the one least likely to still
            // be on screen.
            self.pending.remove(0);
        }
    }

    /// Whether newly queued keys have no decode in flight to bring the frame
    /// that dispatches them. Asked at the end of a frame.
    pub(crate) fn take_undispatched(&mut self) -> bool {
        // With the grid at its cap nothing more will be dispatched, and asking
        // again every frame would never stop.
        std::mem::take(&mut self.queued) && self.in_flight.is_empty() && self.room() > 0
    }

    /// Absorb finished decodes and dispatch newly-wanted ones. Call once per
    /// frame, before the surfaces that draw thumbnails.
    ///
    /// Returns whether work is outstanding, so the caller can keep painting
    /// (channel sends don't wake egui on their own).
    pub(crate) fn pump(&mut self, ctx: &Context) -> bool {
        self.frame = self.frame.wrapping_add(1);
        self.ensure_pool(ctx);
        self.drain_finished(ctx);
        self.dispatch();
        // Deliberately *no* `request_repaint` here. Each worker nudges the
        // context when it finishes a decode, which is the event actually worth
        // waking for; requesting one merely because work is outstanding spins
        // the UI at full rate for the whole fill (and makes
        // `egui_kittest`'s `run()`, which loops while an immediate repaint is
        // pending, never terminate).
        self.is_busy()
    }

    /// Upload at most [`UPLOAD_BUDGET`] finished decodes as textures.
    fn drain_finished(&mut self, ctx: &Context) {
        for _ in 0..UPLOAD_BUDGET {
            let Some((key, image)) = self.pool.as_ref().and_then(Pool::try_recv) else {
                break;
            };
            self.absorb(ctx, key, image);
        }
    }

    /// Upload one finished decode and release its slot.
    fn absorb(&mut self, ctx: &Context, key: ThumbKey, image: Option<PreviewImage>) {
        self.in_flight.remove(&key);
        if self.outdated.remove(&key) {
            return;
        }
        let handle = image.as_ref().map(|img| {
            rgba_to_texture(
                ctx,
                &format!("thumb-{}", key.path().display()),
                [img.width as usize, img.height as usize],
                &img.rgba,
            )
        });
        if let (Some(tex), Some(img)) = (&handle, image.as_ref()) {
            self.samples.insert(
                tex.id(),
                crate::v2_glass::tiny(img.width as usize, img.height as usize, &img.rgba),
            );
        }
        #[cfg(feature = "stress-harness")]
        if handle.is_some() {
            ctx.data_mut(|d| *d.get_temp_mut_or_default::<u64>(decoded_id()) += 1);
        }
        self.recent.insert(key.clone(), self.frame);
        self.textures.insert(key, handle);
        self.evict();
    }

    /// Drop the least recently wanted textures, sparing those on screen.
    fn evict(&mut self) {
        while self.textures.len() > TEXTURE_CAP {
            let Some((old, wanted)) = self.recent.iter().min_by_key(|(_, frame)| **frame) else {
                break;
            };
            let on_screen = self.frame.wrapping_sub(*wanted) <= STALE_FRAMES;
            if on_screen && self.textures.len() <= LIVE_CAP {
                break;
            }
            let old = old.clone();
            self.recent.remove(&old);
            if let Some(Some(t)) = self.textures.remove(&old) {
                self.samples.remove(&t.id());
            }
        }
    }

    /// Queued, running and uploaded counts, for the stress harness.
    #[cfg(feature = "stress-harness")]
    pub(crate) fn depths(&self) -> (usize, usize, usize) {
        (
            self.pending.len(),
            self.in_flight.len(),
            self.textures.len(),
        )
    }

    /// How many more decodes fit beside the textures on screen.
    fn room(&self) -> usize {
        if self.textures.len() + self.in_flight.len() < LIVE_CAP {
            return usize::MAX;
        }
        let frame = self.frame;
        let on_screen = self.recent.values();
        let on_screen = on_screen.filter(|f| frame.wrapping_sub(**f) <= STALE_FRAMES);
        LIVE_CAP.saturating_sub(on_screen.count())
    }

    /// Send wanted keys to the pool, newest first, dropping any that went
    /// [`STALE_FRAMES`] frames without being re-requested.
    fn dispatch(&mut self) {
        let room = self.room();
        if room == 0 {
            self.pending.clear(); // a full screen of textures: show placeholders
        }
        let Some(pool) = &self.pool else {
            return;
        };
        let frame = self.frame;
        // Anything not re-requested recently is off-screen now; drop it rather
        // than decode a cell the user has already scrolled past.
        self.pending
            .retain(|(_, requested)| frame.saturating_sub(*requested) <= STALE_FRAMES);

        // Newest last, so popping from the back is newest-first.
        // Retain the backlog here where it can be reprioritized each frame.
        self.pending.sort_by_key(|p| p.1);
        while self.in_flight.len() < crate::thumb_pool::decode_threads().min(room) {
            let Some((key, _)) = self.pending.pop() else {
                break;
            };
            if self.textures.contains_key(&key) || self.in_flight.contains(&key) {
                continue;
            }
            if !pool.send(key.clone()) {
                break; // pool gone
            }
            self.in_flight.insert(key);
            self.dispatched += 1;
        }
    }

    /// Whether `key` has been asked about at all — queued, in flight, or
    /// already resolved. Lets a test count requests per frame without
    /// depending on how fast the pool answers them.
    #[cfg(test)]
    pub(crate) fn is_requested(&self, key: &ThumbKey) -> bool {
        self.textures.contains_key(key)
            || self.in_flight.contains(key)
            || self.pending.iter().any(|(k, _)| k == key)
    }

    /// Whether any decode is queued or running. Drives the repaint request in
    /// [`Self::pump`], and lets a test settle before querying cell labels.
    pub(crate) fn is_busy(&self) -> bool {
        !self.in_flight.is_empty() || !self.pending.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn debug_state(&self) -> String {
        format!(
            "pending={} in_flight={} textures={} pool={} dispatched={}",
            self.pending.len(),
            self.in_flight.len(),
            self.textures.len(),
            self.pool.is_some(),
            self.dispatched,
        )
    }

    /// Drop GPU textures (e.g. after the catalog reloads).
    ///
    /// Deliberately does **not** clear the disk cache: that is what makes a
    /// reload re-read 256px JPEGs instead of re-decoding RAWs. `reload_assets`
    /// calls this from many sites, and each one used to re-arm a full
    /// N-thumbnail decode.
    pub fn clear(&mut self) {
        self.textures.clear();
        self.recent.clear();
        self.samples.clear();
        self.pending.clear();
        // `in_flight` is intentionally kept, so the next frame does not
        // dispatch duplicates of work already in progress.
        self.outdated.extend(self.in_flight.iter().cloned());
    }

    /// Total decodes dispatched to a worker over this store's lifetime. Tests
    /// assert on this rather than on wall time.
    #[cfg(test)]
    pub(crate) fn dispatched(&self) -> u64 {
        self.dispatched
    }

    /// Point this store at `cache` instead of the per-user data dir. Must be
    /// called before the pool starts, which is why tests set it at
    /// construction; the pool captures the cache when it spawns.
    #[cfg(test)]
    pub(crate) fn set_cache_for_test(&mut self, cache: ThumbCache) {
        self.cache = Some(cache);
    }

    /// How many distinct keys a surface asked for this frame — dispatched plus
    /// still queued. The viewport-gate tests assert on this rather than on
    /// `dispatched`, which a fast pool can drain before the assertion runs.
    #[cfg(test)]
    pub(crate) fn requested_keys(&self) -> usize {
        self.pending.len() + self.in_flight.len() + self.textures.len()
    }

    /// Decode through `pool` instead of spawning workers.
    #[cfg(test)]
    pub(crate) fn set_pool_for_test(&mut self, pool: Pool) {
        self.pool = Some(pool);
    }

    fn ensure_pool(&mut self, ctx: &Context) {
        if self.pool.is_some() {
            return;
        }
        // Under `cfg(test)` the per-user cache is off limits: the suite runs
        // hundreds of tests in parallel against one data dir, so sharing it
        // makes thumbnail state depend on test interleaving (and on whatever
        // the developer's real cache happens to hold). A test that wants to
        // exercise caching injects its own via `set_cache_for_test`.
        #[cfg(test)]
        let fallback = || ThumbCache::new(std::env::temp_dir().join("rpe-test-thumbs-unused"));
        #[cfg(not(test))]
        let fallback = ThumbCache::in_data_dir;
        let cache = self.cache.get_or_insert_with(fallback).clone();
        self.pool = Some(Pool::spawn(ctx, cache));
    }
}

/// Thumbnails decoded so far in this run, for the stress harness.
#[cfg(feature = "stress-harness")]
pub(crate) fn decoded(ctx: &Context) -> u64 {
    ctx.data(|d| d.get_temp(decoded_id()).unwrap_or_default())
}

#[cfg(feature = "stress-harness")]
fn decoded_id() -> egui::Id {
    egui::Id::new("stress thumbnails decoded")
}

#[cfg(test)]
#[path = "thumbs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "thumbs_stress_tests.rs"]
mod stress;
