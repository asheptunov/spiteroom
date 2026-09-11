//! Persistent on-disk thumbnail cache (#345, decisions 7 and 8).
//!
//! Thumbnails are content-addressed by the *source* file's absolute path and
//! mtime, so an edited-in-place original self-invalidates and no explicit
//! eviction-on-change is needed. Entries are JPEG q85 at [`THUMB_MAX_WIDTH`]:
//! a 50k-photo cache is ~0.5 GB as JPEG versus ~8.7 GB as raw RGBA.
//!
//! A file with no recoverable preview caches a zero-byte `.none` marker, so the
//! expensive `render_preview` fallback is not re-run on every launch. That
//! preserves across restarts both negative caches the in-memory store used to
//! keep only for the session.
//!
//! [`THUMB_CACHE_VERSION`] is part of every filename. Bump it whenever the
//! stored format changes (thumbnail width, encoder settings) so a format change
//! invalidates rather than silently mixing old and new entries.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rpe_core::PreviewImage;
use sha2::{Digest, Sha256};

/// Stored-format version, embedded in every cache filename. Bump on any change
/// to the thumbnail width or the encoder settings.
pub(crate) const THUMB_CACHE_VERSION: u32 = 1;

/// JPEG quality for cached thumbnails. 85 is visually lossless at 256px while
/// keeping a large catalog's cache well under the size cap.
const THUMB_JPEG_QUALITY: u8 = 85;

/// Default cache size cap, trimmed LRU-by-atime at startup only. Binds at
/// roughly 100k photos, so the trim path is genuinely reachable rather than
/// dead code at the target scale.
pub(crate) const DEFAULT_CACHE_CAP_BYTES: u64 = 1_024 * 1_024 * 1_024;

/// Where cached thumbnails live, and the key derivation for them. Holding the
/// root in a value (rather than reading `app_paths` at each call) is what lets
/// tests point the cache at a `tempfile::TempDir`.
#[derive(Clone)]
pub(crate) struct ThumbCache {
    root: PathBuf,
    /// Decodes this cache could not answer, counted per cache rather than
    /// globally so a test reading it is unaffected by the rest of the suite
    /// running in parallel. Shared across clones, since the workers each hold
    /// one.
    misses: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// What a cache lookup found: a decoded thumbnail, a remembered "this file has
/// no recoverable preview", or nothing cached yet.
pub(crate) enum Cached {
    Image(PreviewImage),
    /// A `.none` marker: decode already ran and recovered nothing.
    NoPreview,
    Miss,
}

impl ThumbCache {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            misses: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// How many lookups this cache answered with [`Cached::Miss`] — i.e. how
    /// many RAW decodes it failed to spare. The acceptance check for the disk
    /// cache asserts on this rather than on wall time.
    #[cfg(test)]
    pub(crate) fn misses(&self) -> usize {
        self.misses.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Record a miss. Every `Cached::Miss` return from `get` goes through here.
    fn miss(&self) -> Cached {
        self.misses
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Cached::Miss
    }

    /// The cache rooted at the per-user data dir — the production location.
    pub(crate) fn in_data_dir() -> Self {
        Self::new(crate::app_paths::data_dir().join("thumbs"))
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Cache filename stem for `path` at `mtime`: a hash of the absolute path
    /// plus the mtime plus the format version. Hashing the path (rather than
    /// sanitizing it) keeps the name a fixed length regardless of how long or
    /// how exotic the source path is.
    fn stem(path: &Path, mtime_ns: u128) -> String {
        let mut hasher = Sha256::new();
        hasher.update(path.as_os_str().as_encoded_bytes());
        let digest = hasher.finalize();
        format!("{digest:x}-{mtime_ns}-v{THUMB_CACHE_VERSION}")
    }

    /// Modification time of `path` in nanoseconds since the epoch. `None` when
    /// the file is gone or its mtime is unreadable, which makes the whole
    /// cache a no-op for that file rather than risking a stale hit under a key
    /// that can't express the file's version.
    fn mtime_ns(path: &Path) -> Option<u128> {
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        let since = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        Some(since.as_nanos())
    }

    /// Both candidate paths for `path`'s current version: the JPEG and the
    /// negative marker.
    fn entry_paths(&self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        let stem = Self::stem(path, Self::mtime_ns(path)?);
        Some((
            self.root.join(format!("{stem}.jpg")),
            self.root.join(format!("{stem}.none")),
        ))
    }

    /// Read `path`'s cached thumbnail, if the cache holds one for its current
    /// mtime. Decode failures are treated as a miss: a truncated or corrupt
    /// entry should be re-generated, not surfaced as an error.
    pub(crate) fn get(&self, path: &Path) -> Cached {
        let Some((jpg, none)) = self.entry_paths(path) else {
            return self.miss();
        };
        if none.exists() {
            // Touch so the LRU trim sees this entry as live even though
            // reading it decodes nothing.
            touch(&none);
            return Cached::NoPreview;
        }
        let Ok(bytes) = std::fs::read(&jpg) else {
            return self.miss();
        };
        match decode_jpeg(&bytes) {
            Some(img) => {
                touch(&jpg);
                Cached::Image(img)
            }
            None => self.miss(),
        }
    }

    /// Store `img` as `path`'s thumbnail. Called on a worker thread after a
    /// successful decode; failures are logged and otherwise ignored, since a
    /// cache write that doesn't land only costs a future re-decode.
    pub(crate) fn put(&self, path: &Path, img: &PreviewImage) {
        let Some((jpg, _)) = self.entry_paths(path) else {
            return;
        };
        let Some(bytes) = encode_jpeg(img) else {
            return;
        };
        self.write_entry(&jpg, &bytes);
    }

    /// Remember that `path` has no recoverable preview, as a zero-byte marker.
    pub(crate) fn put_none(&self, path: &Path) {
        let Some((_, none)) = self.entry_paths(path) else {
            return;
        };
        self.write_entry(&none, &[]);
    }

    /// Write `bytes` to `target` via a temporary file in the same directory,
    /// then rename. A concurrent reader therefore never observes a partially
    /// written entry and mistake it for a corrupt one.
    fn write_entry(&self, target: &Path, bytes: &[u8]) {
        if std::fs::create_dir_all(&self.root).is_err() {
            return;
        }
        let tmp = target.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, bytes).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        if std::fs::rename(&tmp, target).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Bump an entry's mtime so [`trim`]'s LRU ordering reflects recent *reads*,
/// not just writes. Best-effort: a cache whose atimes don't update still
/// works, it just trims in a less useful order.
fn touch(path: &Path) {
    if let Ok(file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Delete least-recently-used entries until the cache fits `cap_bytes`.
///
/// Runs as a background task at launch and never mid-session (decision 8): a
/// mid-session sweep could delete a thumbnail the grid is about to ask for, and
/// nothing here coordinates with the in-flight set.
pub(crate) fn trim(root: &Path, cap_bytes: u64) -> u64 {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    // (mtime, size, path) for every cache entry. Entries whose metadata is
    // unreadable are skipped rather than guessed at.
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            let ext = path.extension()?.to_str()?;
            if ext != "jpg" && ext != "none" {
                return None;
            }
            let md = e.metadata().ok()?;
            Some((md.modified().ok()?, md.len(), path))
        })
        .collect();

    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= cap_bytes {
        return 0;
    }
    // Oldest first, so deleting from the front evicts least-recently-used.
    files.sort_by_key(|(mtime, _, _)| *mtime);

    let mut freed = 0;
    for (_, len, path) in files {
        if total <= cap_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            freed += len;
        }
    }
    freed
}

/// Encode a thumbnail as JPEG. `None` if the buffer doesn't describe a valid
/// image or the encoder fails, in which case nothing is cached.
///
/// JPEG carries no alpha, so the RGBA source is narrowed to RGB here and
/// widened back in [`decode_jpeg`]. Thumbnails are opaque camera previews, so
/// nothing is lost — but it does mean the cache must never be used for an image
/// whose alpha matters.
fn encode_jpeg(img: &PreviewImage) -> Option<Vec<u8>> {
    use image::codecs::jpeg::JpegEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    let rgb: Vec<u8> = img
        .rgba
        .chunks_exact(4)
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, THUMB_JPEG_QUALITY)
        .write_image(&rgb, img.width, img.height, ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

/// Decode a cached JPEG back to the RGBA form the texture upload wants. The
/// alpha channel `encode_jpeg` dropped comes back fully opaque.
fn decode_jpeg(bytes: &[u8]) -> Option<PreviewImage> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    Some(PreviewImage {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
#[path = "thumb_cache_tests.rs"]
mod tests;
